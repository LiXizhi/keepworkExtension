//! `keepwork-mcp` entry point. Binds loopback only; an occupied port means the
//! daemon is already running (single-daemon rule), which is not an error.

use keepwork_mcp::config::InstanceInfo;
use keepwork_mcp::http::{self, AppState};
use keepwork_mcp::identity::Identity;
use keepwork_mcp::{cli, config, mcp, paths};
use std::sync::Arc;

fn main() {
    if let Some(status) = keepwork_mcp::ssh_files::run_helper() {
        std::process::exit(status);
    }
    let args = match cli::parse(std::env::args().skip(1)) {
        Ok(args) => args,
        Err(message) => {
            eprintln!("{message}");
            std::process::exit(2);
        }
    };
    if args.help {
        println!("{}", cli::USAGE);
        return;
    }
    if let Some(policy) = &args.ssh_files_policy {
        if args.port.is_some()
            || args.root.is_some()
            || args.agent_tool_proxy.is_some()
            || args.build_info
            || args.require_auth.is_some()
        {
            eprintln!("SSH file service cannot start a daemon or another adapter");
            std::process::exit(2);
        }
        std::process::exit(keepwork_mcp::ssh_files::serve_stdio(std::path::Path::new(
            policy,
        )));
    }
    if args.build_info {
        println!("{}", keepwork_mcp::identity::build_info_document());
        return;
    }
    let runtime = match tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
    {
        Ok(runtime) => runtime,
        Err(error) => {
            eprintln!("keepwork-mcp: cannot start runtime: {error}");
            std::process::exit(1);
        }
    };
    std::process::exit(runtime.block_on(run(args)));
}

async fn run(args: cli::Args) -> i32 {
    if let Some(endpoint) = args.agent_tool_proxy {
        // This is a private stdio MCP child of a native CLI, not another daemon.
        return match keepwork_mcp::agents::context::proxy_main(&endpoint).await {
            Ok(()) => 0,
            Err(_) => 1,
        };
    }
    let port = config::resolve_port(args.port);
    let require_auth = config::resolve_require_auth(args.require_auth);
    let root = paths::resolve_workspace_root(args.root.as_deref());
    let token = match config::read_or_create_token() {
        Ok(token) => token,
        Err(error) => {
            eprintln!("keepwork-mcp: cannot read token: {error}");
            return 1;
        }
    };
    let identity = Identity::from_env(
        std::env::var("KEEPWORK_MCP_HOST_KIND").ok(),
        std::env::var("KEEPWORK_MCP_HOST_VERSION").ok(),
    );
    let started_at = http::now_iso();
    let listener = match tokio::net::TcpListener::bind((config::BIND_HOST, port)).await {
        Ok(listener) => listener,
        Err(error) if error.kind() == std::io::ErrorKind::AddrInUse => {
            println!("keepwork-mcp already running on port {port}");
            return 0;
        }
        Err(error) => {
            eprintln!("keepwork-mcp failed to listen on {port}: {error}");
            return 1;
        }
    };

    // An attaching process must not load/rewrite user data. Offline persona
    // maintenance reserves this port and leaves a lock before touching files.
    if config::mcp_home_dir()
        .join("persona-maintenance.lock")
        .exists()
    {
        eprintln!("keepwork-mcp: persona maintenance is in progress; retry after it finishes");
        return 1;
    }
    let state = Arc::new(AppState::new(
        port,
        root.clone(),
        require_auth,
        token,
        identity,
    ));
    // Prewarm optional terminal readiness only after owning the loopback port.
    // The legacy backend probes on its own worker, so HTTP and cloud chat can
    // start immediately and an attaching process never spawns another agent.
    let _ = keepwork_mcp::terminal::health();

    let _ = config::write_instance(&InstanceInfo {
        instance_id: state.instance_id.clone(),
        pid: std::process::id(),
        port,
        started_at: started_at.clone(),
        name: keepwork_mcp::SERVER_NAME.to_string(),
    });
    println!(
        "keepwork-mcp listening on http://{}:{}/mcp",
        config::BIND_HOST,
        port
    );
    println!("dashboard: http://{}:{}/dashboard", config::BIND_HOST, port);
    println!("workspace root: {}", root.display());
    println!(
        "auth: {}",
        if require_auth {
            "token required"
        } else {
            "open (no token)"
        }
    );

    let prune_state = Arc::clone(&state);
    tokio::spawn(async move {
        loop {
            tokio::time::sleep(std::time::Duration::from_secs(60)).await;
            mcp::prune_idle(&prune_state);
            prune_state.terminals.prune();
        }
    });

    let tick_personas = Arc::clone(&state.personas);
    let tick_presence = Arc::clone(&state.presence);
    tokio::spawn(async move {
        let mut interval = tokio::time::interval(std::time::Duration::from_secs(15));
        interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        loop {
            interval.tick().await;
            tick_personas.tick(&tick_presence, chrono::Utc::now().timestamp_millis());
        }
    });

    #[cfg(all(windows, not(target_vendor = "win7")))]
    tokio::spawn(keepwork_mcp::personas::run_wechat_background_drafts(
        Arc::clone(&state),
    ));

    #[cfg(any(target_os = "macos", all(windows, not(target_vendor = "win7"))))]
    tokio::spawn(keepwork_mcp::personas::run_visual_replies(Arc::clone(
        &state,
    )));

    // Messaging pump + binding resume runs for the process lifetime.
    tokio::spawn(keepwork_mcp::personas::run_circles_background(Arc::clone(
        &state,
    )));
    tokio::spawn(keepwork_mcp::messaging::MessagingService::run_background(
        Arc::clone(&state.messaging),
    ));

    let messaging = Arc::clone(&state.messaging);
    let agents = Arc::clone(&state.agents);
    let app = http::router(state);
    let shutdown_messaging = Arc::clone(&messaging);
    let shutdown_agents = Arc::clone(&agents);
    let server = axum::serve(listener, app).with_graceful_shutdown(async move {
        shutdown_signal().await;
        shutdown_messaging.close().await;
        shutdown_agents.close().await;
    });
    let code = match server.await {
        Ok(()) => 0,
        Err(error) => {
            eprintln!("keepwork-mcp server error: {error}");
            1
        }
    };
    messaging.close().await;
    agents.close().await;
    config::clear_instance();
    code
}

async fn shutdown_signal() {
    #[cfg(unix)]
    {
        use tokio::signal::unix::{signal, SignalKind};
        let mut terminate = match signal(SignalKind::terminate()) {
            Ok(stream) => stream,
            Err(_) => {
                let _ = tokio::signal::ctrl_c().await;
                return;
            }
        };
        tokio::select! {
            _ = tokio::signal::ctrl_c() => {}
            _ = terminate.recv() => {}
        }
    }
    #[cfg(not(unix))]
    {
        let _ = tokio::signal::ctrl_c().await;
    }
}

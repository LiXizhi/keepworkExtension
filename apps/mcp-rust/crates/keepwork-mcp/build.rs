use sha2::{Digest, Sha256};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::Command;
#[path = "src/build_timestamp.rs"]
mod build_timestamp;

// The dashboard and native window scripts are shared with Node. Keep their exports static:
// this deliberately rejects JavaScript evaluation, interpolation and escaped
// ordinary templates rather than silently shipping a different Rust UI.
fn shared_literal<'a>(source: &'a str, name: &str) -> &'a str {
    let declaration = format!("export const {name} = ");
    let (_, value) = source
        .split_once(&declaration)
        .unwrap_or_else(|| panic!("Missing shared export {name}"));
    let (value, raw) = if let Some(value) = value.strip_prefix("String.raw`") {
        (value, true)
    } else {
        (
            value
                .strip_prefix('`')
                .unwrap_or_else(|| panic!("Shared export {name} must be a static template")),
            false,
        )
    };
    let (literal, remainder) = value
        .split_once('`')
        .unwrap_or_else(|| panic!("Unterminated shared export {name}"));
    assert!(
        remainder.starts_with(';') && !literal.contains("${") && (raw || !literal.contains('\\')),
        "Shared export {name} contains an unsupported template expression or escape"
    );
    literal
}

fn source_files(directory: &Path, files: &mut Vec<PathBuf>) {
    for entry in std::fs::read_dir(directory).expect("read Rust sources") {
        let path = entry.expect("source entry").path();
        if path.is_dir() {
            source_files(&path, files);
        } else if matches!(
            path.extension().and_then(|s| s.to_str()),
            Some("rs" | "m" | "ps1" | "onnx" | "txt")
        ) {
            files.push(path);
        }
    }
}

fn main() {
    // The build identity must track every Git state change (new commits, branch
    // switches, worktree moves). File watching cannot cover all of those, so
    // always re-run this script; the crate itself still recompiles only when
    // its sources change.
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-env-changed=SOURCE_DATE_EPOCH");
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .expect("Compilation clock precedes Unix epoch")
        .as_secs();
    let source_date_epoch = match std::env::var("SOURCE_DATE_EPOCH") {
        Ok(value) => Some(value),
        Err(std::env::VarError::NotPresent) => None,
        Err(error) => panic!("Invalid SOURCE_DATE_EPOCH: {error}"),
    };
    let (built_at_unix, built_at_source) =
        build_timestamp::select_timestamp(source_date_epoch.as_deref(), now)
            .expect("Invalid build timestamp");
    // Cargo can reuse this executable after a checkout/cache has moved. Resolve
    // inputs from the current invocation rather than its compilation directory.
    let crate_dir =
        PathBuf::from(std::env::var_os("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR"));
    let workspace = crate_dir.join("../..");
    let mut files = Vec::new();
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("macos") {
        let file = crate_dir.join("src/personas/wechat_macos.m");
        cc::Build::new()
            .file(&file)
            .flag("-fobjc-arc")
            .flag("-fblocks")
            .compile("wechat_macos");
        for framework in [
            "AppKit",
            "ApplicationServices",
            "Vision",
            "CoreMedia",
            "CoreVideo",
            "VideoToolbox",
            "Security",
            "CoreGraphics",
        ] {
            println!("cargo:rustc-link-lib=framework={framework}");
        }
        println!("cargo:rustc-link-arg=-Wl,-weak_framework,ScreenCaptureKit");
    }
    source_files(&crate_dir.join("src"), &mut files);
    files.extend([crate_dir.join("Cargo.toml"), crate_dir.join("build.rs")]);
    let mut entries = files
        .into_iter()
        .map(|path| {
            let name = format!(
                "crate/{}",
                path.strip_prefix(&crate_dir)
                    .unwrap()
                    .to_string_lossy()
                    .replace('\\', "/")
            );
            (name, path)
        })
        .collect::<Vec<_>>();
    for name in ["Cargo.toml", "Cargo.lock"] {
        entries.push((format!("workspace/{name}"), workspace.join(name)));
    }
    let shared_cli = crate_dir.join("../../../../src/mcp/dashboardCli.ts");
    let shared_source = std::fs::read_to_string(&shared_cli).expect("read shared CLI dashboard");
    for (name, filename) in [
        ("dashboardCliStyles", "dashboard-cli.css"),
        ("dashboardCliHtml", "dashboard-cli.html"),
        ("dashboardCliScript", "dashboard-cli.js"),
    ] {
        std::fs::write(
            Path::new(&std::env::var("OUT_DIR").unwrap()).join(filename),
            shared_literal(&shared_source, name),
        )
        .expect("write shared CLI dashboard asset");
    }
    entries.push(("shared/src/mcp/dashboardCli.ts".into(), shared_cli));
    let read_wechat = |name: &str| {
        let relative = format!("src/core/{name}.ts");
        let path = crate_dir.join("../../../..").join(&relative);
        let text = std::fs::read_to_string(&path).expect("read shared WeChat script");
        ((format!("shared/{relative}"), path), text)
    };
    let (main_entry, mut script_source) = read_wechat("wechatWindowScript");
    entries.push(main_entry);
    // Resolve only these fixed static resources, once each. Never evaluate JS,
    // follow arbitrary imports, or accept interpolation inside a resource part.
    for name in [
        "wechatWindowNative",
        "wechatWindowDirectory",
        "wechatWindowHistory",
        "wechatWindowSend",
    ] {
        let (entry, source) = read_wechat(name);
        let placeholder = format!("${{{name}}}");
        assert_eq!(
            script_source.matches(&placeholder).count(),
            1,
            "Shared WeChat script must reference {name} exactly once"
        );
        script_source = script_source.replacen(&placeholder, shared_literal(&source, name), 1);
        entries.push(entry);
    }
    let script = shared_literal(&script_source, "wechatWindowScript").replace("\r\n", "\n");
    let out_dir = PathBuf::from(std::env::var_os("OUT_DIR").unwrap());
    std::fs::write(out_dir.join("wechat-window.ps1"), &script).expect("write shared WeChat script");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        let gzip = std::fs::File::create(out_dir.join("wechat-window.ps1.gz"))
            .expect("create bundled WeChat script");
        let mut encoder = flate2::write::GzEncoder::new(gzip, flate2::Compression::best());
        encoder
            .write_all(script.as_bytes())
            .expect("compress shared WeChat script");
        encoder.finish().expect("finish compressed WeChat script");
    }
    entries.sort_by(|a, b| a.0.cmp(&b.0));
    let mut hash = Sha256::new();
    println!("cargo:rerun-if-changed=src");
    for (name, path) in entries {
        println!("cargo:rerun-if-changed={}", path.display());
        let content = std::fs::read(&path).expect("read build input");
        hash.update(name.as_bytes());
        hash.update([0]);
        hash.update(content.len().to_string().as_bytes());
        hash.update([0]);
        hash.update(&content);
    }
    let source_hash = format!("{:x}", hash.finalize());
    // Resolve Git metadata through Git itself, including linked worktrees and
    // packed refs; the crate is nested four levels below the repository root.
    let git_path = |name: &str| {
        Command::new("git")
            .args(["rev-parse", "--git-path", name])
            .current_dir(&crate_dir)
            .output()
            .ok()
            .filter(|output| output.status.success())
            .and_then(|output| String::from_utf8(output.stdout).ok())
            .map(|path| crate_dir.join(path.trim()))
    };
    if let Some(head) = git_path("HEAD") {
        println!("cargo:rerun-if-changed={}", head.display());
        if let Ok(value) = std::fs::read_to_string(head) {
            if let Some(reference) = value.trim().strip_prefix("ref: ") {
                if let Some(path) = git_path(reference).filter(|path| path.is_file()) {
                    println!("cargo:rerun-if-changed={}", path.display());
                }
            }
        }
    }
    if let Some(path) = git_path("packed-refs").filter(|path| path.is_file()) {
        println!("cargo:rerun-if-changed={}", path.display());
    }
    let commit = Command::new("git")
        .args(["rev-parse", "HEAD"])
        .current_dir(&crate_dir)
        .output()
        .ok()
        .filter(|output| output.status.success())
        .and_then(|output| String::from_utf8(output.stdout).ok())
        .map(|value| value.trim().to_string())
        .filter(|value| value.len() == 40);
    if let Some(commit) = &commit {
        println!("cargo:rustc-env=KEEPWORK_MCP_BUILD_COMMIT={commit}");
    }
    let target = std::env::var("TARGET").unwrap();
    let legacy = target == "x86_64-win7-windows-msvc"
        || std::env::var_os("CARGO_FEATURE_WIN7_COMPAT").is_some();
    let variant = if legacy {
        "\"variant\":\"win7-win8\",\"minWindows\":[6,1,7601],"
    } else if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        "\"wechatOcrModel\":\"sidecar-v1\","
    } else {
        ""
    };
    let document = format!(
        "{{\"marker\":\"keepwork-mcp-build-v1\",\"product\":\"keepwork-mcp-runtime\",\"engine\":\"rust\",\"version\":\"{}\",\"commit\":\"{}\",\"target\":\"{}\",\"sourceHash\":\"{}\",{}\"builtAtUnix\":{},\"builtAtSource\":\"{}\",\"capabilities\":{{\"agentSessionApi\":\"v1\",\"agentInventoryApi\":\"v1\",\"agentContextApi\":\"v1\",\"agentModeApi\":\"v1\",\"agentImageTurnApi\":\"v1\"}},\"endMarker\":\"keepwork-mcp-build-end\"}}",
        std::env::var("CARGO_PKG_VERSION").unwrap(), commit.unwrap_or_default(),
        target, source_hash, variant, built_at_unix, built_at_source
    );
    std::fs::write(
        Path::new(&std::env::var("OUT_DIR").unwrap()).join("build-info.json"),
        document,
    )
    .expect("write build identity");
}

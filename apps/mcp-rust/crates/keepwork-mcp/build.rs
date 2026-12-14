use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};
use std::process::Command;
#[path = "src/build_timestamp.rs"]
mod build_timestamp;

// The account panel is shared with the Node daemon. Keep these exports static:
// this deliberately rejects JavaScript evaluation, interpolation and escaped
// ordinary templates rather than silently shipping a different Rust UI.
fn dashboard_literal<'a>(source: &'a str, name: &str) -> &'a str {
    let declaration = format!("export const {name} = ");
    let (_, value) = source
        .split_once(&declaration)
        .unwrap_or_else(|| panic!("Missing shared dashboard export {name}"));
    let (value, raw) = if let Some(value) = value.strip_prefix("String.raw`") {
        (value, true)
    } else {
        (
            value.strip_prefix('`').unwrap_or_else(|| {
                panic!("Shared dashboard export {name} must be a static template")
            }),
            false,
        )
    };
    let (literal, remainder) = value
        .split_once('`')
        .unwrap_or_else(|| panic!("Unterminated shared dashboard export {name}"));
    assert!(
        remainder.starts_with(';') && !literal.contains("${") && (raw || !literal.contains('\\')),
        "Shared dashboard export {name} contains an unsupported template expression or escape"
    );
    literal
}

fn source_files(directory: &Path, files: &mut Vec<PathBuf>) {
    for entry in std::fs::read_dir(directory).expect("read Rust sources") {
        let path = entry.expect("source entry").path();
        if path.is_dir() {
            source_files(&path, files);
        } else if path
            .extension()
            .is_some_and(|extension| extension == "rs" || extension == "m" || extension == "h")
        {
            files.push(path);
        }
    }
}

fn extract_json_string_field(raw: &str, key: &str) -> Option<String> {
    let needle = format!("\"{key}\"");
    let start = raw.find(&needle)? + needle.len();
    let rest = raw[start..].trim_start();
    let rest = rest.strip_prefix(':')?.trim_start();
    let rest = rest.strip_prefix('"')?;
    let mut out = String::new();
    let mut chars = rest.chars();
    while let Some(ch) = chars.next() {
        match ch {
            '"' => return Some(out),
            '\\' => out.push(chars.next()?),
            _ => out.push(ch),
        }
    }
    None
}

fn extract_json_u16_field(raw: &str, key: &str) -> Option<u16> {
    let needle = format!("\"{key}\"");
    let start = raw.find(&needle)? + needle.len();
    let rest = raw[start..].trim_start().strip_prefix(':')?.trim_start();
    let digits: String = rest.chars().take_while(|c| c.is_ascii_digit()).collect();
    digits.parse::<u16>().ok()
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
    let repo_brand = crate_dir.join("../../../../brand.config.json");
    let mut files = Vec::new();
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
            dashboard_literal(&shared_source, name),
        )
        .expect("write shared CLI dashboard asset");
    }
    entries.push(("shared/src/mcp/dashboardCli.ts".into(), shared_cli));
    let mut runtime_product = "keepwork-mcp-runtime".to_string();
    let mut service_name = "keepwork-mcp".to_string();
    let mut mcp_port: u16 = 8089;
    let mut model_protocol = "keepwork".to_string();
    if repo_brand.is_file() {
        if let Ok(raw) = std::fs::read_to_string(&repo_brand) {
            if let Some(product) = extract_json_string_field(&raw, "mcpRuntimeProduct") {
                if !product.trim().is_empty() {
                    runtime_product = product;
                }
            }
            if let Some(name) = extract_json_string_field(&raw, "mcpServiceName") {
                if !name.trim().is_empty() {
                    service_name = name;
                }
            }
            if let Some(port) = extract_json_u16_field(&raw, "mcpPort") {
                if port >= 1024 {
                    mcp_port = port;
                }
            }
            if let Some(proto) = extract_json_string_field(&raw, "modelProtocol") {
                if !proto.trim().is_empty() {
                    model_protocol = proto;
                }
            }
        }
        entries.push(("repo/brand.config.json".to_string(), repo_brand));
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
    } else {
        ""
    };
    let out_dir = PathBuf::from(std::env::var("OUT_DIR").unwrap());
    let is_macos = std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("macos");
    #[cfg(target_os = "macos")]
    if is_macos {
        let bridge = crate_dir.join("src/macos_control/macos_bridge.m");
        if bridge.is_file() {
            println!("cargo:rerun-if-changed={}", bridge.display());
            let obj_path = out_dir.join("keepwork_macos_bridge.o");
            let lib_path = out_dir.join("libkeepwork_macos_bridge.a");
            let mut clang = Command::new("clang");
            clang
                .arg("-c")
                .arg("-fobjc-arc")
                .arg("-O2")
                .arg("-Wno-deprecated-declarations");
            if target.starts_with("aarch64-") {
                clang.args(["-arch", "arm64"]);
            } else if target.starts_with("x86_64-") {
                clang.args(["-arch", "x86_64"]);
            }
            let compile = clang
                .arg(&bridge)
                .arg("-o")
                .arg(&obj_path)
                .output()
                .expect("invoke clang for macos_bridge.m");
            assert!(
                compile.status.success(),
                "clang macos_bridge.m failed: {}",
                String::from_utf8_lossy(&compile.stderr)
            );
            let archive = Command::new("ar")
                .args(["crs"])
                .arg(&lib_path)
                .arg(&obj_path)
                .output()
                .expect("invoke ar for libkeepwork_macos_bridge.a");
            assert!(
                archive.status.success(),
                "ar libkeepwork_macos_bridge.a failed: {}",
                String::from_utf8_lossy(&archive.stderr)
            );
            println!("cargo:rustc-link-search=native={}", out_dir.display());
            println!("cargo:rustc-link-lib=static=keepwork_macos_bridge");
            for framework in ["Cocoa", "ApplicationServices", "CoreGraphics", "ImageIO"] {
                println!("cargo:rustc-link-lib=framework={framework}");
            }
            println!("cargo:rustc-link-arg=-Wl,-weak_framework,ScreenCaptureKit");
        }
    }
    let mac_cap = if is_macos {
        ",\"macControlApi\":\"v1\",\"computerUseApi\":\"v1\",\"screenshotApi\":\"v1\""
    } else {
        ""
    };
    let document = format!(
        "{{\"marker\":\"keepwork-mcp-build-v1\",\"product\":\"{}\",\"engine\":\"rust\",\"version\":\"{}\",\"commit\":\"{}\",\"target\":\"{}\",\"sourceHash\":\"{}\",{}\"builtAtUnix\":{},\"builtAtSource\":\"{}\",\"capabilities\":{{\"agentSessionApi\":\"v1\",\"agentProgressSyncApi\":\"v1\",\"agentInventoryApi\":\"v1\",\"agentContextApi\":\"v1\",\"agentModeApi\":\"v1\",\"agentImageTurnApi\":\"v1\",\"modelProtocol\":\"{}\"{}}},\"endMarker\":\"keepwork-mcp-build-end\"}}",
        runtime_product,
        std::env::var("CARGO_PKG_VERSION").unwrap(), commit.unwrap_or_default(),
        target, source_hash, variant, built_at_unix, built_at_source, model_protocol, mac_cap
    );
    std::fs::write(out_dir.join("build-info.json"), document).expect("write build identity");
    let brand_consts = format!(
        "// Auto-generated from brand.config.json — do not hand-edit.\n\
         pub const SERVER_NAME: &str = {service_name:?};\n\
         pub const RUNTIME_PRODUCT: &str = {runtime_product:?};\n\
         pub const DEFAULT_PORT: u16 = {mcp_port};\n"
    );
    std::fs::write(out_dir.join("brand_consts.rs"), brand_consts)
        .expect("write mcp brand constants");
}

//! TypeScript and JavaScript navigation policy: typescript-language-server loads the project's
//! own `typescript` and tsconfig language-service plugins, so like rust-analyzer it only starts
//! for a trusted project.

use std::path::{Path, PathBuf};

pub(crate) const MISSING_MSG: &str = "typescript-language-server is not on PATH (install it with \
     `npm i -g typescript-language-server typescript`)";
pub(crate) const LOADING_MSG: &str =
    "typescript-language-server is still loading this project; try again in a few seconds";

/// Extra time the first request to a newly started server may take: with the syntax server off it
/// waits for the project to load (about 8 s for a 1,200-file React Native app on a busy laptop).
const COLD_LOAD: std::time::Duration = std::time::Duration::from_secs(20);

/// The deadline and budget of a request, extended when it is the first to a new server.
pub(crate) fn cold_budget(
    cold: bool,
    deadline: tokio::time::Instant,
    budget: std::time::Duration,
) -> (tokio::time::Instant, std::time::Duration) {
    if cold {
        (deadline + COLD_LOAD, budget + COLD_LOAD)
    } else {
        (deadline, budget)
    }
}

const ROOT_MARKERS: [&str; 3] = ["tsconfig.json", "jsconfig.json", "package.json"];

pub(crate) fn is_ts_lang(lang: &str) -> bool {
    matches!(lang, "typescript" | "javascript")
}

/// The slot/config key for a nav file: `lang_from_ext` plus the module extensions diagnostics
/// does not map.
pub(crate) fn lang_for(path: &Path) -> Option<&'static str> {
    match path.extension()?.to_str()? {
        "mts" | "cts" => Some("typescript"),
        "mjs" | "cjs" => Some("javascript"),
        _ => crate::registry::lang_from_ext(path),
    }
}

pub(crate) fn language_id(path: &Path, lang: &'static str) -> &'static str {
    match path.extension().and_then(|ext| ext.to_str()) {
        Some("tsx") => "typescriptreact",
        Some("jsx") => "javascriptreact",
        _ => lang,
    }
}

pub(crate) fn untrusted_msg(root: &Path) -> String {
    format!(
        "{} is not a trusted project, so typescript-language-server (which loads the project's \
         typescript and tsconfig plugins) was not started; run `forge trust` there to enable \
         TypeScript navigation",
        root.display()
    )
}

pub(crate) fn gate(lang: &str, root: &Path, trusted: impl Fn(&Path) -> bool) -> Result<(), String> {
    if is_ts_lang(lang) && !trusted(root) {
        return Err(untrusted_msg(root));
    }
    Ok(())
}

/// Options for typescript-language-server.
///
/// `useSyntaxServer: never`: by default a second, syntax-only tsserver answers while the real one
/// loads the project, and it answers wrongly without saying so (a cold `hover` says `any`,
/// `symbols` lists only the open file, `definition` stops at the import line). With it off the
/// first request waits for the loaded project instead.
///
/// `path`: the server refuses to start for a project without its own `typescript` install (no
/// `node_modules`: a fresh clone, a scripts folder), so it is pointed at the one behind `tsserver`
/// on `PATH`. Left out when the project has its own, or when there is no global one either (the
/// server then says what is missing).
pub(crate) fn initialization_options(root: &Path) -> serde_json::Value {
    let mut tsserver = serde_json::json!({ "useSyntaxServer": "never" });
    let own = root
        .ancestors()
        .any(|dir| dir.join("node_modules/typescript/lib/tsserver.js").exists());
    if !own {
        if let Some(lib) = crate::registry::which("tsserver").and_then(|l| global_tsserver(&l)) {
            tsserver["path"] = serde_json::json!(lib);
        }
    }
    serde_json::json!({ "tsserver": tsserver })
}

/// `<package>/lib/tsserver.js` for a `tsserver` launcher (`<package>/bin/tsserver`, usually
/// reached through a symlink on `PATH`).
fn global_tsserver(launcher: &Path) -> Option<PathBuf> {
    let launcher = launcher.canonicalize().ok()?;
    let lib = launcher.parent()?.parent()?.join("lib").join("tsserver.js");
    lib.exists().then_some(lib)
}

/// Nearest ancestor of `path` holding tsconfig.json, jsconfig.json or package.json, staying
/// inside `workspace`; the workspace itself when there is none.
pub(crate) fn root(path: &Path, workspace: &Path) -> PathBuf {
    let mut dir = path.parent();
    while let Some(candidate) = dir {
        if !candidate.starts_with(workspace) {
            break;
        }
        if ROOT_MARKERS
            .iter()
            .any(|marker| candidate.join(marker).exists())
        {
            return candidate.to_path_buf();
        }
        dir = candidate.parent();
    }
    workspace.to_path_buf()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn module_extensions_map_to_the_two_languages() {
        for (file, lang) in [
            ("a.ts", "typescript"),
            ("a.tsx", "typescript"),
            ("a.mts", "typescript"),
            ("a.cts", "typescript"),
            ("a.js", "javascript"),
            ("a.jsx", "javascript"),
            ("a.mjs", "javascript"),
            ("a.cjs", "javascript"),
        ] {
            assert_eq!(lang_for(Path::new(file)), Some(lang), "{file}");
        }
        assert_eq!(lang_for(Path::new("a.py")), Some("python"));
        assert_eq!(lang_for(Path::new("a.txt")), None);
        assert_eq!(
            language_id(Path::new("a.tsx"), "typescript"),
            "typescriptreact"
        );
        assert_eq!(language_id(Path::new("a.mjs"), "javascript"), "javascript");
    }

    #[test]
    fn gate_requires_trust_for_ts_and_js_only() {
        let root = Path::new("/w/app");
        assert!(gate("python", root, |_| false).is_ok());
        assert!(gate("typescript", root, |_| true).is_ok());
        for lang in ["typescript", "javascript"] {
            let msg = gate(lang, root, |_| false).unwrap_err();
            assert!(
                msg.contains("/w/app") && msg.contains("forge trust"),
                "{msg}"
            );
        }
        assert!(MISSING_MSG.contains("npm i -g typescript-language-server typescript"));
    }

    #[cfg(unix)]
    #[test]
    fn a_global_typescript_is_found_through_its_launcher_symlink() {
        let dir = tempfile::tempdir().unwrap();
        let base = dir.path().canonicalize().unwrap();
        let package = base.join("lib/node_modules/typescript");
        std::fs::create_dir_all(package.join("bin")).unwrap();
        std::fs::create_dir_all(package.join("lib")).unwrap();
        std::fs::write(package.join("bin/tsserver"), "").unwrap();
        std::fs::create_dir_all(base.join("bin")).unwrap();
        let link = base.join("bin/tsserver");
        std::os::unix::fs::symlink(package.join("bin/tsserver"), &link).unwrap();
        assert_eq!(global_tsserver(&link), None, "no lib/tsserver.js yet");
        std::fs::write(package.join("lib/tsserver.js"), "").unwrap();
        assert_eq!(
            global_tsserver(&link),
            Some(package.join("lib/tsserver.js"))
        );
    }

    #[test]
    fn a_project_with_its_own_typescript_gets_no_override() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("app").join("pkg");
        let lib = dir.path().join("app/node_modules/typescript/lib");
        std::fs::create_dir_all(&root).unwrap();
        std::fs::create_dir_all(&lib).unwrap();
        std::fs::write(lib.join("tsserver.js"), "").unwrap();
        assert_eq!(
            initialization_options(&root),
            serde_json::json!({ "tsserver": { "useSyntaxServer": "never" } })
        );
    }

    #[test]
    fn root_is_the_nearest_marker_inside_the_workspace() {
        let dir = tempfile::tempdir().unwrap();
        let ws = dir.path().canonicalize().unwrap();
        let file = ws.join("pkg").join("src").join("a.ts");
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(&file, "").unwrap();
        assert_eq!(root(&file, &ws), ws);
        std::fs::write(ws.join("package.json"), "{}").unwrap();
        assert_eq!(root(&file, &ws), ws);
        std::fs::write(ws.join("pkg").join("tsconfig.json"), "{}").unwrap();
        assert_eq!(root(&file, &ws), ws.join("pkg"));
        // A marker above the workspace is ignored.
        assert_eq!(
            root(&file, &ws.join("pkg").join("src")),
            ws.join("pkg").join("src")
        );
    }
    use crate::nav::{NavFailure, NavOp, NavPayload, NavRequest};
    use crate::LspRegistry;
    use forge_config::{project_trust::TRUST_ENV, LspConfig, LspServerEntry};
    use serde_json::{json, Value};
    use serial_test::serial;

    fn frame(value: &Value) -> Vec<u8> {
        let body = serde_json::to_vec(value).unwrap();
        let mut out = format!("Content-Length: {}\r\n\r\n", body.len()).into_bytes();
        out.extend(body);
        out
    }

    fn scripted(dir: &Path, answer: Value) -> LspRegistry {
        let replay = dir.join("replay");
        // The cold tsserver gets a throwaway hover (id 2) before the real request (id 3).
        let frames = [
            json!({"jsonrpc":"2.0","id":1,"result":{"capabilities":{}}}),
            json!({"jsonrpc":"2.0","id":2,"result":null}),
            json!({"jsonrpc":"2.0","id":3,"result":answer}),
        ];
        std::fs::write(&replay, frames.iter().flat_map(frame).collect::<Vec<u8>>()).unwrap();
        let mut config = LspConfig::default();
        config.servers.insert(
            "typescript".into(),
            LspServerEntry {
                command: "/bin/sh".into(),
                args: vec![
                    "-c".into(),
                    format!("cat {}; exec sleep 30", replay.display()),
                ],
            },
        );
        LspRegistry::from_config_nav(&config)
    }

    async fn ask(
        registry: &LspRegistry,
        op: NavOp,
        file: &Path,
        ws: &Path,
        line: u32,
        symbol: &str,
    ) -> Result<crate::nav::NavResult, NavFailure> {
        registry
            .navigate(&NavRequest {
                op,
                path: file,
                workspace: ws,
                line,
                symbol,
                occurrence: 1,
            })
            .await
    }

    fn range(line: u32, from: u32, to: u32) -> Value {
        json!({"start": {"line": line, "character": from}, "end": {"line": line, "character": to}})
    }

    fn project(dir: &Path) -> (PathBuf, PathBuf) {
        let ws = dir.canonicalize().unwrap();
        std::fs::write(ws.join("tsconfig.json"), "{}").unwrap();
        let file = ws.join("main.mts");
        std::fs::write(&file, "import { helper } from './util';\nhelper(1);\n").unwrap();
        (ws, file)
    }

    #[tokio::test]
    #[serial]
    async fn untrusted_projects_are_refused_naming_forge_trust() {
        let dir = tempfile::tempdir().unwrap();
        let (ws, file) = project(dir.path());
        std::env::remove_var(TRUST_ENV);
        let registry = scripted(dir.path(), Value::Null);
        let err = ask(&registry, NavOp::Definition, &file, &ws, 2, "helper")
            .await
            .unwrap_err();
        assert!(
            matches!(&err, NavFailure::Unavailable(m) if m.contains("forge trust") && m.contains("TypeScript")),
            "{err:?}"
        );
    }

    #[tokio::test]
    #[serial]
    async fn trusted_projects_answer_every_op_through_the_scripted_server() {
        std::env::set_var(TRUST_ENV, "1");
        let dir = tempfile::tempdir().unwrap();
        let (ws, file) = project(dir.path());
        let uri = format!("file://{}", ws.join("util.ts").display());
        let loc = json!({"uri": uri, "range": range(0, 16, 22)});

        let registry = scripted(dir.path(), json!([loc.clone()]));
        let found = ask(&registry, NavOp::Definition, &file, &ws, 2, "helper").await;
        let NavPayload::Locations(found) = found.unwrap().payload else {
            panic!("expected locations")
        };
        assert_eq!((found[0].line, found[0].col), (1, 17));
        drop(registry);

        let registry = scripted(dir.path(), json!([loc.clone(), loc.clone()]));
        let found = ask(&registry, NavOp::References, &file, &ws, 2, "helper").await;
        let NavPayload::Locations(found) = found.unwrap().payload else {
            panic!("expected locations")
        };
        assert_eq!(found.len(), 2);
        drop(registry);

        let registry = scripted(dir.path(), json!([loc]));
        let found = ask(&registry, NavOp::Implementation, &file, &ws, 2, "helper").await;
        assert!(matches!(found.unwrap().payload, NavPayload::Locations(f) if f.len() == 1));
        drop(registry);

        let registry = scripted(
            dir.path(),
            json!({"contents": {"kind": "markdown", "value": "```typescript\nfunction helper(x: number): number\n```"}}),
        );
        let found = ask(&registry, NavOp::Hover, &file, &ws, 2, "helper").await;
        assert!(
            matches!(found.unwrap().payload, NavPayload::Hover(Some(t)) if t == "function helper(x: number): number")
        );
        drop(registry);

        let symbols = json!([{"name": "helper", "kind": 12, "location": {"uri": uri, "range": range(0, 0, 1)}}]);
        let registry = scripted(dir.path(), symbols);
        let found = ask(&registry, NavOp::Symbols, &file, &ws, 1, "help").await;
        assert!(matches!(found.unwrap().payload, NavPayload::Symbols(f) if f[0].name == "helper"));
        std::env::remove_var(TRUST_ENV);
    }

    #[tokio::test]
    #[serial]
    async fn a_missing_binary_names_the_install_command() {
        std::env::set_var(TRUST_ENV, "1");
        let dir = tempfile::tempdir().unwrap();
        let (ws, file) = project(dir.path());
        let registry = LspRegistry::from_config_nav(&LspConfig::default());
        let path = std::env::var_os("PATH");
        std::env::set_var("PATH", dir.path().join("empty"));
        let err = ask(&registry, NavOp::Hover, &file, &ws, 2, "helper").await;
        match path {
            Some(path) => std::env::set_var("PATH", path),
            None => std::env::remove_var("PATH"),
        }
        std::env::remove_var(TRUST_ENV);
        let err = err.unwrap_err();
        assert!(
            matches!(&err, NavFailure::Unavailable(m) if m.contains("npm i -g typescript-language-server typescript")),
            "{err:?}"
        );
    }

    /// Needs `typescript-language-server` on PATH; skips (passes) otherwise, and when the server
    /// cannot start without a `typescript` install.
    #[tokio::test]
    #[serial]
    async fn live_typescript_server_resolves_definition_and_references() {
        if crate::registry::which("typescript-language-server").is_none() {
            eprintln!("skipped: typescript-language-server is not installed");
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let ws = dir.path().canonicalize().unwrap();
        std::fs::write(
            ws.join("tsconfig.json"),
            r#"{"compilerOptions":{"strict":true,"module":"commonjs","target":"es2020"},"include":["*.ts"]}"#,
        )
        .unwrap();
        std::fs::write(
            ws.join("util.ts"),
            "export function helper(x: number): number {\n  return x + 1;\n}\n",
        )
        .unwrap();
        let main = ws.join("main.ts");
        std::fs::write(
            &main,
            "import { helper } from './util';\nexport const a = helper(1);\nexport const b = helper(2);\n",
        )
        .unwrap();
        // The server resolves `typescript` from the project's node_modules. The temp project has
        // none, so link a global install in when one exists; without it the server refuses to
        // start and the test skips below.
        let global = std::env::var("FORGE_TEST_TYPESCRIPT")
            .into_iter()
            .chain(["/usr/lib/node_modules/typescript".to_string()])
            .chain(["/usr/local/lib/node_modules/typescript".to_string()])
            .find(|path| Path::new(path).join("lib/tsserver.js").exists());
        if let Some(global) = global {
            std::fs::create_dir(ws.join("node_modules")).unwrap();
            std::os::unix::fs::symlink(global, ws.join("node_modules/typescript")).unwrap();
        }
        let config = LspConfig::default();
        let registry = LspRegistry::from_config_nav(&config);
        std::env::set_var(TRUST_ENV, "1");
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(90);
        let run = |op, file: PathBuf, line, symbol: &'static str| {
            let registry = &registry;
            let ws = ws.clone();
            async move { ask(registry, op, &file, &ws, line, symbol).await }
        };
        let definition = loop {
            match run(NavOp::Definition, main.clone(), 2, "helper").await {
                Ok(found) => break Ok(found),
                Err(NavFailure::Unavailable(m)) if m.contains("still loading") => {}
                Err(other) => break Err(other),
            }
            assert!(std::time::Instant::now() < deadline, "never resolved");
            tokio::time::sleep(std::time::Duration::from_secs(1)).await;
        };
        let definition = match definition {
            Ok(found) => found,
            Err(NavFailure::Unavailable(m)) if m.contains("initialization failed") => {
                std::env::remove_var(TRUST_ENV);
                eprintln!("skipped: typescript-language-server cannot start here: {m}");
                return;
            }
            Err(other) => panic!("{other:?}"),
        };
        let NavPayload::Locations(found) = definition.payload else {
            panic!("expected locations")
        };
        assert!(
            found[0].path.as_ref().unwrap().ends_with("util.ts"),
            "{found:?}"
        );

        let refs = run(NavOp::References, main.clone(), 2, "helper")
            .await
            .unwrap();
        let symbols = run(NavOp::Symbols, main.clone(), 1, "helper")
            .await
            .unwrap();
        std::env::remove_var(TRUST_ENV);
        let NavPayload::Symbols(symbols) = symbols.payload else {
            panic!("expected symbols")
        };
        assert!(
            symbols
                .iter()
                .any(|s| s.name == "helper"
                    && s.path.as_ref().is_some_and(|p| p.ends_with("util.ts"))),
            "{symbols:?}"
        );
        let NavPayload::Locations(refs) = refs.payload else {
            panic!("expected locations")
        };
        let main_uses = refs
            .iter()
            .filter(|l| l.path.as_ref().is_some_and(|p| p.ends_with("main.ts")))
            .count();
        assert!(main_uses >= 3, "import + two calls expected: {refs:?}");
        assert!(refs
            .iter()
            .any(|l| l.path.as_ref().is_some_and(|p| p.ends_with("util.ts"))));
    }
}

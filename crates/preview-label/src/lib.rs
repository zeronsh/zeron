const SWITCHES: &[&str] = &[
    "-u", "-B", "-O", "-OO", "-E", "-s", "-S", "-I", "-q", "-b", "-bb", "-d", "-i", "-v",
    "--inspect", "--inspect-brk", "--watch", "--trace-warnings", "--no-warnings",
    "--enable-source-maps", "--hot", "--smol",
];

fn secret_flag(flag: &str) -> bool {
    let name = flag.trim_start_matches('-').to_ascii_lowercase();
    ["token", "secret", "passw", "auth", "credential", "cookie", "key"]
        .iter()
        .any(|word| name.contains(word))
}

pub fn process_label(args: &[String]) -> String {
    fn base(path: &str) -> &str {
        path.rsplit('/').next().unwrap_or(path)
    }
    fn plain(word: &str, extra: &str) -> bool {
        !word.is_empty()
            && word.len() <= 40
            && word
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || "._-".contains(c) || extra.contains(c))
    }
    let Some(first) = args.first() else {
        return String::new();
    };
    let program = base(first);
    if !plain(program, "") {
        return String::new();
    }
    if first.contains("/deps/")
        && let Some((name, hash)) = program.rsplit_once('-')
        && hash.len() == 16
        && hash.bytes().all(|b| b.is_ascii_hexdigit())
    {
        return format!("cargo test {name}");
    }
    let rest = &args[1..];
    let inline = rest
        .iter()
        .any(|a| matches!(a.as_str(), "-c" | "-e" | "--eval" | "-p" | "--print"));
    let words = || {
        let mut out: Vec<&String> = Vec::new();
        let mut value = false;
        for arg in rest {
            if std::mem::take(&mut value) {
                continue;
            }
            if arg == "--" {
                continue;
            }
            if arg.starts_with('-') {
                value = !arg.contains('=') && (secret_flag(arg) || !SWITCHES.contains(&arg.as_str()));
                continue;
            }
            out.push(arg);
        }
        out.into_iter()
    };
    let lower = program.to_ascii_lowercase();
    if lower.starts_with("python") {
        if let Some(i) = rest.iter().position(|a| a == "-m")
            && let Some(module) = rest.get(i + 1)
            && !module.starts_with('-')
            && plain(module, "")
        {
            return format!("{program} -m {module}");
        }
        if !inline && let Some(script) = words().next().map(|s| base(s)) && plain(script, "") {
            return format!("{program} {script}");
        }
        return program.to_string();
    }
    if matches!(lower.as_str(), "node" | "bun" | "deno" | "ruby" | "perl" | "php") {
        if inline {
            return program.to_string();
        }
        return match words().next() {
            Some(script) if script.contains("node_modules/") => {
                let after = script.rsplit("node_modules/").next().unwrap_or(script);
                let after = after.strip_prefix(".bin/").unwrap_or(after);
                let package = if after.starts_with('@') {
                    after.splitn(3, '/').take(2).collect::<Vec<_>>().join("/")
                } else {
                    after.split('/').next().unwrap_or(after).to_string()
                };
                if plain(&package, "@/") { package } else { program.to_string() }
            }
            Some(script) if plain(base(script), "") => format!("{program} {}", base(script)),
            _ => program.to_string(),
        };
    }
    if matches!(
        lower.as_str(),
        "npm" | "pnpm" | "yarn" | "npx" | "bunx" | "uv" | "uvx" | "cargo" | "go" | "dotnet"
    ) {
        let mut words = words();
        let Some(sub) = words.next() else {
            return program.to_string();
        };
        if matches!(lower.as_str(), "npx" | "bunx" | "uvx") {
            return if plain(sub, "@/") { format!("{program} {sub}") } else { program.to_string() };
        }
        if !matches!(
            sub.as_str(),
            "run" | "dev" | "start" | "serve" | "test" | "exec" | "watch" | "preview" | "x"
        ) {
            return program.to_string();
        }
        if matches!(sub.as_str(), "run" | "exec" | "x")
            && let Some(script) = words.next()
            && plain(script, ":")
        {
            return format!("{program} {sub} {script}");
        }
        return format!("{program} {sub}");
    }
    program.to_string()
}

pub fn shown_command(args: &[String]) -> Vec<String> {
    fn url(arg: &str) -> Option<String> {
        let (scheme, rest) = arg.split_once("://")?;
        let rest = rest.split(['?', '#']).next().unwrap_or(rest);
        let rest = match rest.split_once('@') {
            Some((user, host)) if !user.contains('/') => format!("…@{host}"),
            _ => rest.to_string(),
        };
        Some(format!("{scheme}://{rest}"))
    }
    let mut hide_next = false;
    args.iter()
        .map(|arg| {
            if std::mem::take(&mut hide_next) && !arg.starts_with('-') {
                return "…".to_string();
            }
            if let Some((name, _)) = arg.split_once('=')
                && !name.contains('/')
                && secret_flag(name)
            {
                return format!("{name}=…");
            }
            if arg.starts_with('-') && !arg.contains('=') && secret_flag(arg) {
                hide_next = true;
            }
            url(arg).unwrap_or_else(|| arg.clone())
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_process_is_named_by_its_program_and_what_it_runs_only() {
        let label = |a: &[&str]| process_label(&a.iter().map(|s| s.to_string()).collect::<Vec<_>>());
        assert_eq!(label(&["/usr/bin/python3", "-m", "http.server", "8000"]), "python3 -m http.server");
        assert_eq!(label(&["python", "app.py", "--token=abc"]), "python app.py");
        assert_eq!(label(&["python", "-c", "print(1)"]), "python");
        assert_eq!(label(&["node", "/w/server.js", "--port", "3000"]), "node server.js");
        assert_eq!(label(&["node", "/w/node_modules/.bin/vite"]), "vite");
        assert_eq!(label(&["node", "/w/node_modules/@scope/cli/bin/run.js"]), "@scope/cli");
        assert_eq!(label(&["npm", "run", "dev"]), "npm run dev");
        assert_eq!(label(&["cargo", "test", "-p", "x"]), "cargo test");
        assert_eq!(label(&["/w/target/debug/deps/zeron_engine-0123456789abcdef", "--x"]), "cargo test zeron_engine");
        assert_eq!(label(&["/usr/bin/zeron-engine", "serve", "--token", "abc"]), "zeron-engine");
        assert_eq!(label(&[]), "");
        assert_eq!(label(&["node", "-p", "3000", "server.js"]), "node");
        assert_eq!(label(&["node", "--port", "3000", "server.js"]), "node server.js");
        assert_eq!(label(&["node", "--inspect", "server.js"]), "node server.js");
        assert_eq!(label(&["python3", "-u", "app.py"]), "python3 app.py");
        assert_eq!(label(&["python3", "--token", "abc", "app.py"]), "python3 app.py");
        assert_eq!(label(&["node", "--api-key", "s3cr3t", "app.js"]), "node app.js");
        assert_eq!(label(&["node", "--api-key=s3cr3t", "app.js"]), "node app.js");
        assert_eq!(label(&["npx", "--token", "abc", "server"]), "npx server");
        assert_eq!(label(&["npx", "--token=abc", "server"]), "npx server");
        assert_eq!(label(&["npm", "--auth", "abc", "run", "dev"]), "npm run dev");
        assert_eq!(label(&["server", "-p", "3000"]), "server");
        for args in [
            vec!["node", "--token=abc", "https://user:pass@host/x?key=1"],
            vec!["python3", "https://user:pass@host/x?key=1"],
            vec!["npx", "https://user:pass@host/x?key=1"],
            vec!["npm", "run", "--token=abc"],
            vec!["server", "--token=abc", "https://user:pass@host/x?key=1"],
            vec!["npx", "--token", "abc", "server"],
            vec!["node", "--api-key", "s3cr3t", "app.js"],
            vec!["python3", "--password", "abc", "-m", "http.server"],
            vec!["npm", "--auth", "abc"],
            vec!["cargo", "--token", "abc", "run"],
        ] {
            let l = label(&args);
            for secret in ["abc", "s3cr3t", "pass", "key=1", "host"] {
                assert!(!l.contains(secret), "{l:?} from {args:?}");
            }
        }
    }

    #[test]
    fn a_command_hides_what_looks_like_credentials() {
        let args: Vec<String> = [
            "serve",
            "--token",
            "abc",
            "API_KEY=x",
            "--port",
            "1",
            "https://user:pass@host/x?key=1",
        ]
            .iter()
            .map(|s| s.to_string())
            .collect();
        assert_eq!(
            shown_command(&args).join(" "),
            "serve --token … API_KEY=… --port 1 https://…@host/x"
        );
    }
}

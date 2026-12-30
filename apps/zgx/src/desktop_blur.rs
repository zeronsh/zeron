use zgx_desktop::WindowContext;
use zgx_script::{ScriptHost, Value};

pub fn install(cx: &mut WindowContext, host: &ScriptHost) {
    let shared = host.shared("window.blur", Value::Nil);
    #[cfg(target_os = "linux")]
    {
        let Some(dir) = hyprland::socket_dir() else {
            return;
        };
        let (tell, mut heard) = zgx::task::latest::<Option<f64>>();
        if std::thread::Builder::new()
            .name("zeron-desktop-blur".into())
            .spawn(move || hyprland::follow(&dir, tell))
            .is_err()
        {
            return;
        }
        cx.tasks.spawn(async move {
            while let Some(blur) = heard.recv().await {
                shared.set(blur.map_or(Value::Nil, Value::Num));
            }
        });
    }
    #[cfg(not(target_os = "linux"))]
    let _ = (cx, shared);
}

pub fn kawase_deviation(size: i64, passes: i64) -> f64 {
    if size <= 0 {
        return 0.;
    }
    0.55 * size as f64 * f64::from(1u32 << passes.clamp(1, 8))
}

#[cfg(target_os = "linux")]
mod hyprland {
    use serde_json::Value as Json;
    use std::io::{BufRead, BufReader, Read, Write};
    use std::os::unix::net::UnixStream;
    use std::path::{Path, PathBuf};
    use std::time::Duration;

    pub fn socket_dir() -> Option<PathBuf> {
        let signature = std::env::var_os("HYPRLAND_INSTANCE_SIGNATURE")?;
        let runtime = std::env::var_os("XDG_RUNTIME_DIR")?;
        let dir = PathBuf::from(runtime).join("hypr").join(signature);
        dir.join(".socket.sock").exists().then_some(dir)
    }

    pub fn follow(dir: &Path, tell: zgx::task::LatestSender<Option<f64>>) {
        if !tell.send(blur(dir)) {
            return;
        }
        let Ok(events) = UnixStream::connect(dir.join(".socket2.sock")) else {
            return;
        };
        let mut lines = BufReader::new(events);
        let mut line = String::new();
        loop {
            line.clear();
            match lines.read_line(&mut line) {
                Ok(0) | Err(_) => return,
                Ok(_) => {}
            }
            if !matters(&line) {
                continue;
            }
            let _ = lines
                .get_ref()
                .set_read_timeout(Some(Duration::from_millis(150)));
            loop {
                line.clear();
                match lines.read_line(&mut line) {
                    Ok(0) => return,
                    Ok(_) => continue,
                    Err(_) => break,
                }
            }
            let _ = lines.get_ref().set_read_timeout(None);
            if !tell.send(blur(dir)) {
                return;
            }
        }
    }

    pub fn matters(line: &str) -> bool {
        let name = line.split(">>").next().unwrap_or("");
        matches!(
            name,
            "configreloaded"
                | "openwindow"
                | "movewindow"
                | "movewindowv2"
                | "moveworkspace"
                | "moveworkspacev2"
                | "monitoradded"
                | "monitoraddedv2"
                | "monitorremoved"
                | "monitorremovedv2"
        )
    }

    fn ask(dir: &Path, request: &str) -> Option<Json> {
        let mut socket = UnixStream::connect(dir.join(".socket.sock")).ok()?;
        socket.set_read_timeout(Some(Duration::from_secs(1))).ok()?;
        socket
            .set_write_timeout(Some(Duration::from_secs(1)))
            .ok()?;
        socket.write_all(request.as_bytes()).ok()?;
        let mut answer = String::new();
        socket.read_to_string(&mut answer).ok()?;
        serde_json::from_str(&answer).ok()
    }

    fn option(dir: &Path, name: &str) -> Option<i64> {
        let answer = ask(dir, &format!("j/getoption {name}"))?;
        answer["int"]
            .as_i64()
            .or_else(|| answer["bool"].as_bool().map(i64::from))
    }

    fn blur(dir: &Path) -> Option<f64> {
        let pid = i64::from(std::process::id());
        let clients = ask(dir, "j/clients")?;
        let ours: Vec<&Json> = clients
            .as_array()?
            .iter()
            .filter(|c| c["pid"].as_i64() == Some(pid))
            .collect();
        let first = ours.first()?;
        let monitors = ask(dir, "j/monitors")?;
        let scale = (monitors.as_array()?.iter())
            .find(|m| m["id"].as_i64() == first["monitor"].as_i64())
            .and_then(|m| m["scale"].as_f64())
            .filter(|s| *s > 0.)
            .unwrap_or(1.);
        let unblurred = ours.iter().any(|c| {
            c["address"].as_str().is_some_and(|address| {
                ask(dir, &format!("j/getprop address:{address} no_blur"))
                    .is_some_and(|p| p["no_blur"].as_bool() == Some(true))
            })
        });
        let enabled = option(dir, "decoration:blur:enabled")? != 0;
        let deviation = super::kawase_deviation(
            option(dir, "decoration:blur:size")?,
            option(dir, "decoration:blur:passes")?,
        );
        Some(if enabled && !unblurred {
            deviation / scale
        } else {
            0.
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn kawase_deviation_follows_the_measured_blurs() {
        assert!((kawase_deviation(4, 2) - 8.8).abs() < 0.5);
        assert!((kawase_deviation(8, 4) - 70.4).abs() < 1.);
        assert_eq!(kawase_deviation(0, 4), 0.);
        assert_eq!(kawase_deviation(4, 0), kawase_deviation(4, 1));
        assert_eq!(kawase_deviation(4, 12), kawase_deviation(4, 8));
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn only_events_that_may_change_the_blur_are_asked_about() {
        assert!(hyprland::matters("configreloaded>>\n"));
        assert!(hyprland::matters("movewindowv2>>55aa,3,3\n"));
        assert!(hyprland::matters("openwindow>>55aa,3,zeron-zgx,Zeron\n"));
        assert!(!hyprland::matters("activewindow>>zeron-zgx,Zeron\n"));
        assert!(!hyprland::matters("workspacev2>>3,3\n"));
    }
}

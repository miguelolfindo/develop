//! Remote access through Tailscale, when the container has it: the server runs its own
//! Tailscale (userspace networking on a free port, so it needs no special permissions and
//! sits beside any Tailscale the file server already runs)
//! and the setup page's "Connect for remote access" button signs it in. The user's phone, with
//! the Tailscale app signed in to the same account, then reaches the server from anywhere.

use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};

#[derive(Default)]
pub struct State {
    /// Tailscale is in the container and its service started.
    pub available: bool,
    /// The sign-in page to open, while signing in.
    pub login_url: Option<String>,
    /// Signed in and running: the server's name and address on the user's Tailscale network.
    pub running: bool,
    pub name: Option<String>,
    pub address: Option<String>,
    pub problem: Option<String>,
}

pub struct Tailscale {
    socket: PathBuf,
    pub state: Arc<Mutex<State>>,
}

fn found(program: &str) -> bool {
    Command::new(program).arg("version").stdout(Stdio::null()).stderr(Stdio::null()).status().is_ok_and(|s| s.success())
}

impl Tailscale {
    /// Start Tailscale's service with its state in `data` (kept between restarts). Does nothing
    /// when Tailscale is not installed.
    pub fn start(data: &Path) -> Self {
        let dir = data.join("tailscale");
        let socket = dir.join("tailscaled.sock");
        let state = Arc::new(Mutex::new(State::default()));
        let me = Self { socket: socket.clone(), state: state.clone() };
        if !found("tailscaled") || !found("tailscale") {
            return me;
        }
        let _ = std::fs::create_dir_all(&dir);
        let spawned = Command::new("tailscaled")
            .arg("--tun=userspace-networking")
            // Any free port: many file servers already run Tailscale of their own on its usual
            // port, and the server shares the file server's network.
            .arg("--port=0")
            .arg(format!("--statedir={}", dir.display()))
            .arg(format!("--socket={}", socket.display()))
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn();
        match spawned {
            Ok(_) => state.lock().unwrap().available = true,
            Err(e) => state.lock().unwrap().problem = Some(format!("Tailscale did not start: {e}")),
        }
        me
    }

    fn cli(&self) -> Command {
        let mut c = Command::new("tailscale");
        c.arg(format!("--socket={}", self.socket.display()));
        c
    }

    /// Ask Tailscale how it is doing (called when the setup page asks).
    pub fn refresh(&self) {
        if !self.state.lock().unwrap().available {
            return;
        }
        let Ok(out) = self.cli().args(["status", "--json"]).output() else { return };
        let Ok(v) = serde_json::from_slice::<serde_json::Value>(&out.stdout) else { return };
        let mut st = self.state.lock().unwrap();
        st.running = v["BackendState"].as_str() == Some("Running");
        if st.running {
            st.login_url = None;
            st.name = v["Self"]["DNSName"].as_str().map(|s| s.trim_end_matches('.').to_string());
            st.address = v["Self"]["TailscaleIPs"].get(0).and_then(|a| a.as_str()).map(str::to_string);
        } else if let Some(url) = v["AuthURL"].as_str().filter(|u| !u.is_empty()) {
            st.login_url = Some(url.to_string());
        }
    }

    /// The "Connect for remote access" button: start signing in. The sign-in page's address
    /// appears in `state.login_url` a moment later.
    pub fn connect(&self) {
        if !self.state.lock().unwrap().available {
            return;
        }
        let child = self.cli().args(["up", "--hostname=develop-server", "--accept-dns=false"]).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn();
        let mut child = match child {
            Ok(c) => c,
            Err(e) => {
                self.state.lock().unwrap().problem = Some(format!("Could not start signing in: {e}"));
                return;
            }
        };
        let state = self.state.clone();
        let stderr = child.stderr.take();
        std::thread::spawn(move || {
            if let Some(err) = stderr {
                for line in BufReader::new(err).lines().map_while(Result::ok) {
                    if let Some(url) = line.split_whitespace().find(|w| w.starts_with("https://")) {
                        state.lock().unwrap().login_url = Some(url.to_string());
                    }
                }
            }
            let _ = child.wait();
        });
    }

    /// Sign out (the page's "Turn off remote access").
    pub fn disconnect(&self) {
        if self.state.lock().unwrap().available {
            let _ = self.cli().arg("logout").status();
            let mut st = self.state.lock().unwrap();
            st.running = false;
            st.name = None;
            st.address = None;
            st.login_url = None;
        }
    }
}

//! `flare-session-bridge.exe`: `--helper` is the Session bridge plugin's helper (Flare starts it), `--mcp` the stdio MCP
//! server OpenAI's `tunnel-client` starts. stdout carries MCP messages only; notes go to stderr.

use std::io::{self, BufReader};

fn main() {
    let code = match std::env::args().nth(1).as_deref() {
        Some("--helper") => match flare_session_bridge::link::run_helper() {
            Ok(()) => 0,
            Err(e) => {
                eprintln!("flare-session-bridge: {e}");
                1
            }
        },
        Some("--mcp") => {
            let mut backend = flare_session_bridge::link::PipeBackend;
            match flare_session_bridge::mcp::run(
                BufReader::new(io::stdin()),
                io::stdout(),
                &mut backend,
            ) {
                Ok(()) => 0,
                Err(e) => {
                    eprintln!("flare-session-bridge: {e}");
                    1
                }
            }
        }
        _ => {
            eprintln!("usage: flare-session-bridge --mcp   (the MCP server, for tunnel-client)");
            eprintln!(
                "       flare-session-bridge --helper (started by Flare for the Session bridge plugin)"
            );
            2
        }
    };
    std::process::exit(code);
}

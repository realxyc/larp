//! Discord Rich Presence over the desktop client's local IPC pipe: while the
//! title runs, the user's Discord profile shows the game with a timer counting
//! from the start.
//!
//! The presence goes through the game's own Discord application
//! ([`GAME_CLIENT_ID`]), so the card, its name and its artwork are the ones
//! console players see; the timer is the activity's `timestamps.start`, which
//! Discord counts from (nothing is sent again).
//!
//! Nothing here fails the run: no Discord, no pipe, a refused handshake — the
//! module retries quietly in the background and the title is unaffected.

use std::io::{Read, Write};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// Discord's IPC opcodes (`docs.discord.com/developers/topics/rpc`).
const OP_HANDSHAKE: u32 = 0;
const OP_FRAME: u32 = 1;
const OP_CLOSE: u32 = 2;
const OP_PING: u32 = 3;
const OP_PONG: u32 = 4;

/// The largest frame the client sends (`MaxRpcFrameSize`).
const MAX_FRAME: usize = 64 * 1024;

/// The game's own Discord application (`discord.com/api/v9/applications/1445160676522856458/rpc` answers with the name "Grand Theft Auto VI"): the activity it names is the game's card, the same one a console's linked account produces.
const GAME_CLIENT_ID: &str = "1445160676522856458";

/// The name the presence asks Discord to show.
const GAME_NAME: &str = "Grand Theft Auto VI";

/// Starts the presence in the background: the game's own Discord application, showing [`GAME_NAME`]. Called once, just before the title starts.
pub fn start() {
    let started = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let activity = activity_json(GAME_NAME, started);
    let thread = std::thread::Builder::new()
        .name("larp-discord".to_owned())
        .spawn(move || run(GAME_CLIENT_ID, &activity));
    match thread {
        Ok(_) => println!("discord        Rich Presence: \"{GAME_NAME}\", timer from now"),
        Err(e) => println!("discord        off: {e}"),
    }
}

/// Connects, says who we are and keeps the connection alive: the presence lasts as long as the pipe is open, so a lost client only costs a retry.
fn run(client_id: &str, activity: &str) {
    loop {
        if let Some(mut pipe) = connect() {
            let _ = session(&mut pipe, client_id, activity);
        }
        std::thread::sleep(Duration::from_secs(10));
    }
}

/// One connection's lifetime: the handshake, then the activity once the client is ready. Frames are read to answer its pings and to notice a closed pipe.
fn session(pipe: &mut Pipe, client_id: &str, activity: &str) -> std::io::Result<()> {
    let handshake = format!("{{\"v\":1,\"client_id\":\"{}\"}}", escape(client_id));
    write_frame(pipe, OP_HANDSHAKE, &handshake)?;
    let mut sent = false;
    loop {
        let (opcode, payload) = read_frame(pipe)?;
        match opcode {
            OP_FRAME if !sent => {
                // The client answers the handshake with READY; the activity
                // is only accepted after it.
                if payload.contains("\"READY\"") {
                    write_frame(pipe, OP_FRAME, &set_activity(activity))?;
                    sent = true;
                }
            }
            OP_PING => write_frame(pipe, OP_PONG, &payload)?,
            OP_CLOSE => return Ok(()),
            _ => {}
        }
    }
}

/// `SET_ACTIVITY` for this process, with a nonce: the client ignores a repeat of one it has already answered.
fn set_activity(activity: &str) -> String {
    format!(
        "{{\"cmd\":\"SET_ACTIVITY\",\"args\":{{\"pid\":{},\"activity\":{activity}}},\"nonce\":\"{}\"}}",
        std::process::id(),
        nonce(),
    )
}

/// A fresh nonce for each command.
fn nonce() -> String {
    use std::sync::atomic::{AtomicU64, Ordering};
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let n = NEXT.fetch_add(1, Ordering::Relaxed);
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    format!("larp-{now}-{n}")
}

/// The activity object: the game's name (see [`start`]), `Playing`, the `on PC` line, and the start of the session — the timer Discord counts from. 
/// Like any other game's presence: "Playing Grand Theft Auto VI", "on PC", and the elapsed time.
/// The platform badge (the Xbox icon) is not set here: Discord derives it from the application the presence names ([`GAME_CLIENT_ID`]), so it appears with the card without an `assets` entry to upload.
fn activity_json(name: &str, started: u64) -> String {
    format!(
        "{{\"name\":\"{}\",\"type\":0,\"state\":\"on PC\",\"timestamps\":{{\"start\":{started}}},\"instance\":true}}",
        escape(name),
    )
}

/// A JSON string's contents: quotes, backslashes and control characters.
fn escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out
}

/// An 8-byte little-endian header (opcode, payload length) and the payload.
fn write_frame(pipe: &mut impl Write, opcode: u32, payload: &str) -> std::io::Result<()> {
    let mut frame = Vec::with_capacity(8 + payload.len());
    frame.extend_from_slice(&opcode.to_le_bytes());
    frame.extend_from_slice(&(payload.len() as u32).to_le_bytes());
    frame.extend_from_slice(payload.as_bytes());
    pipe.write_all(&frame)?;
    pipe.flush()
}

fn read_frame(pipe: &mut impl Read) -> std::io::Result<(u32, String)> {
    let mut header = [0u8; 8];
    pipe.read_exact(&mut header)?;
    let opcode = u32::from_le_bytes(header[..4].try_into().unwrap_or_default());
    let length = u32::from_le_bytes(header[4..].try_into().unwrap_or_default()) as usize;
    if length > MAX_FRAME {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            format!("discord: a {length}-byte frame"),
        ));
    }
    let mut payload = vec![0u8; length];
    pipe.read_exact(&mut payload)?;
    Ok((opcode, String::from_utf8_lossy(&payload).into_owned()))
}

/// The desktop client's IPC endpoint, `discord-ipc-0` .. `discord-ipc-9`: the first one that accepts the connection (stable and Canary run side by side).
#[cfg(windows)]
type Pipe = std::fs::File;

#[cfg(windows)]
fn connect() -> Option<Pipe> {
    (0..10).find_map(|n| {
        std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open(format!(r"\\.\pipe\discord-ipc-{n}"))
            .ok()
    })
}

#[cfg(unix)]
type Pipe = std::os::unix::net::UnixStream;

#[cfg(unix)]
fn connect() -> Option<Pipe> {
    let dirs: Vec<std::path::PathBuf> = ["XDG_RUNTIME_DIR", "TMPDIR", "TMP", "TEMP"]
        .iter()
        .filter_map(|var| std::env::var_os(var))
        .map(std::path::PathBuf::from)
        .chain([std::path::PathBuf::from("/tmp")])
        .collect();
    (0..10).find_map(|n| {
        dirs.iter().find_map(|dir| {
            std::os::unix::net::UnixStream::connect(dir.join(format!("discord-ipc-{n}"))).ok()
        })
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_activity_names_the_game_and_counts_from_the_start() {
        let json = activity_json("Grand Theft Auto VI", 1_700_000_000);
        assert!(json.contains("\"name\":\"Grand Theft Auto VI\""));
        assert!(json.contains("\"state\":\"on PC\""));
        assert!(json.contains("\"timestamps\":{\"start\":1700000000}"));
        assert!(json.contains("\"type\":0"));
        assert!(!json.contains("details"));
    }

    #[test]
    fn the_default_application_is_the_games_own() {
        assert_eq!(GAME_CLIENT_ID, "1445160676522856458");
        assert!(GAME_CLIENT_ID.chars().all(|c| c.is_ascii_digit()));
        assert_eq!(GAME_NAME, "Grand Theft Auto VI");
    }

    #[test]
    fn a_name_is_escaped_into_json() {
        assert_eq!(escape("a\"b\\c\nd"), "a\\\"b\\\\c\\nd");
        assert_eq!(escape("\u{1}"), "\\u0001");
    }

    #[test]
    fn frames_round_trip() {
        let payload = "{\"v\":1,\"client_id\":\"1\"}";
        let mut frame = Vec::new();
        write_frame(&mut frame, OP_HANDSHAKE, payload).expect("a Vec always writes");
        assert_eq!(&frame[4..8], &(payload.len() as u32).to_le_bytes());
        let mut pipe = std::io::Cursor::new(frame);
        let (opcode, payload) = read_frame(&mut pipe).expect("the frame written above");
        assert_eq!(opcode, OP_HANDSHAKE);
        assert_eq!(payload, "{\"v\":1,\"client_id\":\"1\"}");
    }

    #[test]
    fn the_activity_command_carries_the_process_and_the_activity() {
        let command = set_activity("{\"name\":\"x\"}");
        assert!(command.starts_with("{\"cmd\":\"SET_ACTIVITY\",\"args\":{\"pid\":"));
        assert!(command.contains("\"activity\":{\"name\":\"x\"}"));
        assert_ne!(nonce(), nonce());
    }
}

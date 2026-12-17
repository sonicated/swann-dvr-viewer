//! `probe connect`: run the viewer's Test Connection checks against the DVR
//! through the real `swann` backend (task 5.4, manual verification).

use recorder_core::connection::{failure_message, test_connection};
use recorder_core::{ChannelId, Credentials, Profile};
use swann::backend::SwannBackend;

pub fn main() {
    let mut profile = Profile::default();
    let mut it = std::env::args().skip(2);
    while let Some(flag) = it.next() {
        let v = it.next().unwrap_or_else(|| crate::usage());
        match flag.as_str() {
            "--host" => profile.connection.host = v,
            "--port" => {
                profile.connection.client_port = v.parse().unwrap_or_else(|_| crate::usage())
            }
            "--rtsp-port" => {
                profile.connection.rtsp_port = v.parse().unwrap_or_else(|_| crate::usage())
            }
            "--user" => profile.username = v,
            "--channels" => {
                let pick = crate::parse_channels(&v);
                for id in ChannelId::all() {
                    profile.set_selected(id, pick.contains(&id));
                }
            }
            _ => crate::usage(),
        }
    }
    if let Some(u) = crate::local_secret("user") {
        if profile.username == Profile::default().username {
            profile.username = u;
        }
    }
    if let Err(e) = profile.validate() {
        eprintln!("{e}");
        std::process::exit(2);
    }
    let creds = Credentials::new(profile.username.clone(), crate::password());
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_time()
        .build()
        .unwrap_or_else(|e| {
            eprintln!("runtime: {e}");
            std::process::exit(1)
        });
    let backend = SwannBackend::new();
    println!(
        "# Test Connection: {}@{}",
        profile.username, profile.connection.host
    );
    let started = std::time::Instant::now();
    let result = rt.block_on(test_connection(
        &backend,
        &profile,
        &creds,
        chrono::Utc::now(),
    ));
    match result {
        Err(e) => {
            println!("- connect: FAILED ({e:?})");
            println!("- message: {}", failure_message(&e));
            println!(
                "- automatic retry: {}",
                if e.is_terminal_auth() {
                    "no"
                } else {
                    "allowed"
                }
            );
        }
        Ok(r) => {
            let c = &r.capabilities;
            println!("- signed in: yes");
            println!("- firmware: {}", c.firmware.as_deref().unwrap_or("unknown"));
            println!("- checks used: {}", r.probe_channel);
            println!("- live view: {}", r.live);
            println!("- recording search: {}", r.search);
            println!("- recording replay: {}", r.replay);
            for n in &c.notes {
                println!("- note: {n}");
            }
        }
    }
    println!("- took: {:.1} s", started.elapsed().as_secs_f64());
    println!("- open handles after: {}", backend.open_handle_count());
}

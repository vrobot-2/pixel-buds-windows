//! `cargo run --example status -- <address> [seconds]`: prints what the Buds report.
//! With `--echo`, writes every setting back unchanged to prove writes work.

use pixel_buds::{Event, Session};
use std::{collections::HashSet, env, thread, time::Duration};

fn main() -> std::io::Result<()> {
    let args: Vec<String> = env::args().skip(1).collect();
    let address = args.first().and_then(|a| u64::from_str_radix(a, 16).ok()).expect("hex Bluetooth address");
    let seconds = args.get(1).and_then(|s| s.parse().ok()).unwrap_or(5);
    let echo = args.iter().any(|a| a == "--echo");

    let mut session = Session::open(address)?;
    println!("connected");
    let control = session.control();
    let closer = control.clone();
    thread::spawn(move || {
        thread::sleep(Duration::from_secs(seconds));
        closer.close();
    });
    // Each kind is echoed once; the read that follows a write reports it again.
    let mut echoed = HashSet::new();
    while let Ok(event) = session.next_event() {
        println!("{event:?}");
        let key = match &event {
            Event::Toggle(toggle, _) => 100 + *toggle as u32,
            Event::Noise(_) => 1,
            Event::Equalizer(_) => 2,
            Event::Balance(_) => 3,
            Event::Hold { .. } => 4,
            Event::Cycle(_) => 5,
            Event::Battery(_) => continue,
        };
        if !echo || !echoed.insert(key) {
            continue;
        }
        match event {
            Event::Toggle(toggle, on) => control.set_toggle(toggle, on)?,
            Event::Noise(mode) => control.set_noise(mode)?,
            Event::Equalizer(eq) => control.set_equalizer(eq)?,
            Event::Balance(balance) => control.set_balance(balance)?,
            Event::Hold { left, right } => control.set_hold(left, right)?,
            Event::Cycle(cycle) => control.set_cycle(cycle)?,
            Event::Battery(_) => {}
        }
        println!("wrote it back unchanged");
    }
    Ok(())
}

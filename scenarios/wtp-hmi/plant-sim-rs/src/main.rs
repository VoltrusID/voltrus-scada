//! voltrus-plant-sim: the demo plant behind demo.voltrus.id and the public test servers: the water treatment plant,
//! four vertical sites and a packaging line, served over Modbus TCP, S7comm and EtherNet/IP.
//!
//!     voltrus-plant-sim [--port 5030] [--s7-filler 5102] [--s7-packer 5103] [--enip 5144]
//!     voltrus-plant-sim tags          print the tag tables as JSON (seed.py builds the demo project from them)
//!
//! For the golden tests (tests/golden.rs):
//!     --test-steps N --test-epoch E   no noise, wall clock fixed at E, run N model steps, then serve without ticking
//!     --dump                          with --test-steps: print every model value and exit

mod line;
mod plant;
mod server;
mod tags;
mod util;
mod verticals;

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use tokio::net::TcpListener;

use plant::{DT, Plant, TAGS};

struct Args {
    port: u16,
    s7_filler: u16,
    s7_packer: u16,
    enip: u16,
    test_steps: Option<u64>,
    test_epoch: f64,
    dump: bool,
}

fn parse_args() -> Result<Args, String> {
    let mut a = Args { port: 5030, s7_filler: 5102, s7_packer: 5103, enip: 5144, test_steps: None, test_epoch: 0.0, dump: false };
    let mut it = std::env::args().skip(1);
    while let Some(arg) = it.next() {
        let (flag, inline) = match arg.split_once('=') {
            Some((f, v)) => (f.to_string(), Some(v.to_string())),
            None => (arg.clone(), None),
        };
        if flag == "tags" {
            println!("{}", tags::json());
            std::process::exit(0);
        }
        if flag == "--dump" {
            a.dump = true;
            continue;
        }
        if flag == "-h" || flag == "--help" {
            println!("usage: voltrus-plant-sim [--port 5030] [--s7-filler 5102] [--s7-packer 5103] [--enip 5144]\n       voltrus-plant-sim tags    print the tag tables as JSON");
            std::process::exit(0);
        }
        if flag == "-V" || flag == "--version" {
            println!("voltrus-plant-sim {}", env!("CARGO_PKG_VERSION"));
            std::process::exit(0);
        }
        let val = match inline {
            Some(v) => v,
            None => it.next().ok_or(format!("{flag} needs a value"))?,
        };
        let num = |v: &str| v.parse::<u16>().map_err(|_| format!("{flag}: not a port: {v}"));
        match flag.as_str() {
            "--port" => a.port = num(&val)?,
            "--s7-filler" => a.s7_filler = num(&val)?,
            "--s7-packer" => a.s7_packer = num(&val)?,
            "--enip" => a.enip = num(&val)?,
            "--test-steps" => a.test_steps = Some(val.parse().map_err(|_| "bad --test-steps")?),
            "--test-epoch" => a.test_epoch = val.parse().map_err(|_| "bad --test-epoch")?,
            _ => return Err(format!("unknown argument {flag}")),
        }
    }
    Ok(a)
}

fn main() {
    let args = match parse_args() {
        Ok(a) => a,
        Err(e) => {
            eprintln!("voltrus-plant-sim: {e}");
            std::process::exit(2);
        }
    };
    let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().expect("tokio runtime");
    if let Err(e) = rt.block_on(run(args)) {
        eprintln!("voltrus-plant-sim: {e}");
        std::process::exit(1);
    }
}

async fn run(args: Args) -> std::io::Result<()> {
    if args.test_steps.is_some() {
        util::set_deterministic(args.test_epoch);
    }
    let mut plant = Plant::new();
    if let Some(n) = args.test_steps {
        for k in 1..=n {
            plant.step(k as f64 * DT);
        }
        if args.dump {
            let mut all: Vec<(String, f64)> = Vec::new();
            for (k, v) in plant.v.iter().chain(plant.vert.v.iter()).chain(plant.line.v.iter()) {
                all.push((k.clone(), *v));
            }
            all.sort_by(|a, b| a.0.cmp(&b.0));
            for (k, v) in all {
                println!("{k} {v:?}");
            }
            return Ok(());
        }
    }
    let ticking = args.test_steps.is_none();
    let devices: Vec<(String, usize, u16)> = plant.devices.iter().map(|d| (d.id.to_string(), d.tags.len(), d.base)).collect();
    let shared = Arc::new(Mutex::new(plant));

    let host = "127.0.0.1";
    let modbus = TcpListener::bind((host, args.port)).await?;
    println!("WTP plant sim on {host}:{} — {} float32 tags, holding regs 0..{}", args.port, TAGS.len(), TAGS.len() * 2 - 1);
    for (id, n, base) in devices {
        println!("  {id}: {n} tags at {base}..{}", base as usize + 2 * n - 1);
    }
    let filler = TcpListener::bind((host, args.s7_filler)).await?;
    let packer = TcpListener::bind((host, args.s7_packer)).await?;
    let enip = TcpListener::bind((host, args.enip)).await?;
    println!(
        "Line 2 PLCs: S7-1500 filler on {}, S7-1200 case packer on {}, Omron NJ (EtherNet/IP) on {}, Mitsubishi iQ-R on the Modbus port at D{}",
        args.s7_filler, args.s7_packer, args.enip, line::MELSEC_BASE
    );

    tokio::spawn(server::serve_modbus(modbus, shared.clone()));
    tokio::spawn(server::serve_s7(filler, shared.clone(), line::s7_filler(), 480));
    tokio::spawn(server::serve_s7(packer, shared.clone(), line::s7_packer(), 240));
    tokio::spawn(server::serve_enip(enip, shared.clone(), line::enip_tags()));

    if !ticking {
        std::future::pending::<()>().await;
    }
    // Step, then sleep DT; the WTP clock is monotonic time since start.
    let t0 = Instant::now();
    loop {
        {
            let t = t0.elapsed().as_secs_f64();
            shared.lock().unwrap().step(t);
        }
        tokio::time::sleep(Duration::from_secs_f64(DT)).await;
    }
}

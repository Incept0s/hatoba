//! Serial ports.

use super::{Ctl, Events, Flow, Options, Out, Parity, SerialCfg};
use serialport::{ClearBuffer, DataBits, FlowControl, SerialPort, StopBits};
use std::io::{Read, Write};
use std::sync::atomic::Ordering;
use std::sync::mpsc::Receiver;
use std::time::Duration;

#[derive(Clone, Debug, PartialEq)]
pub struct PortInfo {
    pub device: String,
    /// Product description when the system knows one (USB adapters).
    pub description: String,
}

fn sysfs_description(dev: &str) -> String {
    // /sys/class/tty/<name>/device/../{product,manufacturer} for USB adapters
    let name = dev.rsplit('/').next().unwrap_or(dev);
    let base = std::path::PathBuf::from(format!("/sys/class/tty/{name}/device"));
    let Ok(real) = base.canonicalize() else { return String::new() };
    let mut dir = Some(real.as_path());
    for _ in 0..4 {
        let Some(d) = dir else { break };
        if let Ok(product) = std::fs::read_to_string(d.join("product")) {
            let maker = std::fs::read_to_string(d.join("manufacturer")).unwrap_or_default();
            return format!("{} {}", maker.trim(), product.trim()).trim().to_owned();
        }
        dir = d.parent();
    }
    String::new()
}

/// Ports present on this machine, real devices only.
pub fn list_ports() -> Vec<PortInfo> {
    let mut out: Vec<PortInfo> = Vec::new();
    if let Ok(ports) = serialport::available_ports() {
        for p in ports {
            let mut description = match &p.port_type {
                serialport::SerialPortType::UsbPort(u) => {
                    let m = u.manufacturer.clone().unwrap_or_default();
                    let pr = u.product.clone().unwrap_or_default();
                    format!("{m} {pr}").trim().to_owned()
                }
                serialport::SerialPortType::BluetoothPort => "Bluetooth".to_owned(),
                serialport::SerialPortType::PciPort => String::new(),
                serialport::SerialPortType::Unknown => String::new(),
            };
            if description.is_empty() && cfg!(target_os = "linux") {
                description = sysfs_description(&p.port_name);
            }
            out.push(PortInfo {
                device: p.port_name,
                description,
            });
        }
    }
    #[cfg(target_os = "linux")]
    {
        // pseudo terminals and other devices the enumeration leaves out
        for pat in ["/dev/ttyUSB", "/dev/ttyACM", "/dev/rfcomm", "/dev/ttyAMA", "/dev/ttyS"] {
            for i in 0..8 {
                let dev = format!("{pat}{i}");
                if out.iter().any(|p| p.device == dev) || !std::path::Path::new(&dev).exists() {
                    continue;
                }
                if pat == "/dev/ttyS" {
                    // legacy UART nodes exist even without hardware behind them
                    let t = std::fs::read_to_string(format!("/sys/class/tty/ttyS{i}/type")).unwrap_or_default();
                    if t.trim() == "0" || t.is_empty() {
                        continue;
                    }
                }
                out.push(PortInfo {
                    description: sysfs_description(&dev),
                    device: dev,
                });
            }
        }
    }
    out.sort_by(|a, b| a.device.cmp(&b.device));
    out.dedup_by(|a, b| a.device == b.device);
    out
}

/// `/C=n` and `ComPort=n` of the Windows version name COM ports by number;
/// here the n-th port of the list is meant, COM1 being the first.
pub fn device_for_number(n: u32) -> String {
    let ports = list_ports();
    if n >= 1 {
        if let Some(p) = ports.get(n as usize - 1) {
            return p.device.clone();
        }
    }
    if cfg!(target_os = "macos") {
        format!("/dev/cu.serial{n}")
    } else {
        format!("/dev/ttyS{}", n.saturating_sub(1))
    }
}

fn open(device: &str, cfg: &SerialCfg) -> Result<Box<dyn SerialPort>, String> {
    let builder = serialport::new(device, cfg.baud)
        .data_bits(if cfg.data_bits == 7 { DataBits::Seven } else { DataBits::Eight })
        .parity(match cfg.parity {
            Parity::Odd | Parity::Mark => serialport::Parity::Odd,
            Parity::Even | Parity::Space => serialport::Parity::Even,
            Parity::None => serialport::Parity::None,
        })
        .stop_bits(if cfg.stop_bits == 2 { StopBits::Two } else { StopBits::One })
        .flow_control(match cfg.flow {
            Flow::XonXoff => FlowControl::Software,
            Flow::RtsCts | Flow::DsrDtr => FlowControl::Hardware,
            Flow::None => FlowControl::None,
        })
        .timeout(Duration::from_millis(50));
    let port = builder.open_native().map_err(|e| match e.kind() {
        serialport::ErrorKind::NoDevice => format!("Cannot open {device}. Not found."),
        serialport::ErrorKind::Io(std::io::ErrorKind::PermissionDenied) => format!(
            "Cannot open {device}. Access denied.\n\
             Add your user to the group that owns the device (usually `dialout` or `uucp`) and log in again."
        ),
        _ => format!("Cannot open {device}. {e}"),
    })?;
    stick_parity(&port, cfg.parity);
    let mut port: Box<dyn SerialPort> = Box::new(port);
    if cfg.clear_on_open {
        let _ = port.clear(ClearBuffer::All);
    }
    let _ = port.write_data_terminal_ready(true);
    let _ = port.write_request_to_send(true);
    Ok(port)
}

/// Mark and space parity are "stick" parity (CMSPAR), which the serial
/// library has no notion of.
#[cfg(target_os = "linux")]
fn stick_parity(port: &serialport::TTYPort, parity: Parity) {
    use std::os::fd::AsRawFd;
    if !matches!(parity, Parity::Mark | Parity::Space) {
        return;
    }
    unsafe {
        let fd = port.as_raw_fd();
        let mut t: libc::termios = std::mem::zeroed();
        if libc::tcgetattr(fd, &mut t) == 0 {
            t.c_cflag |= libc::CMSPAR | libc::PARENB;
            if parity == Parity::Mark {
                t.c_cflag |= libc::PARODD;
            } else {
                t.c_cflag &= !libc::PARODD;
            }
            libc::tcsetattr(fd, libc::TCSANOW, &t);
        }
    }
}

#[cfg(not(target_os = "linux"))]
fn stick_parity(_port: &serialport::TTYPort, _parity: Parity) {}

fn modem_bits(port: &mut dyn SerialPort) -> u32 {
    let mut m = 0;
    if port.read_clear_to_send().unwrap_or(false) {
        m |= 1;
    }
    if port.read_data_set_ready().unwrap_or(false) {
        m |= 2;
    }
    if port.read_ring_indicator().unwrap_or(false) {
        m |= 4;
    }
    if port.read_carrier_detect().unwrap_or(false) {
        m |= 8;
    }
    m
}

pub fn run(device: String, opts: Options, ev: Events, out: Receiver<Out>) {
    let mut cfg = opts.serial.clone();
    let mut port = match open(&device, &cfg) {
        Ok(p) => p,
        Err(e) => {
            ev.closed(Some(e));
            return;
        }
    };
    let shared = ev.shared.clone();
    shared.baud.store(cfg.baud, Ordering::SeqCst);
    shared.modem.store(modem_bits(port.as_mut()), Ordering::SeqCst);
    ev.connected(device.clone());

    let mut rd = match port.try_clone() {
        Ok(r) => r,
        Err(e) => {
            ev.closed(Some(format!("Cannot open {device}. {e}")));
            return;
        }
    };
    let (ev_r, shared_r) = (ev.clone(), shared.clone());
    let reader = std::thread::Builder::new().name("tt-serial-read".into()).spawn(move || {
        let mut buf = vec![0u8; 8192];
        let mut tick = 0u32;
        loop {
            if shared_r.closed.load(Ordering::SeqCst) {
                break;
            }
            match rd.read(&mut buf) {
                Ok(0) => {}
                Ok(n) => ev_r.data(buf[..n].to_vec()),
                Err(e) if e.kind() == std::io::ErrorKind::TimedOut => {}
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
                Err(e) => {
                    // unplugged adapter and the like
                    ev_r.closed(Some(format!("Serial port error: {e}")));
                    break;
                }
            }
            tick += 1;
            if tick % 4 == 0 {
                shared_r.modem.store(modem_bits(rd.as_mut()), Ordering::Relaxed);
            }
        }
    });

    while let Ok(msg) = out.recv() {
        match msg {
            Out::Text(d) | Out::Binary(d) | Out::Raw(d) => {
                let n = d.len() as u64;
                let r = if cfg.delay_per_char == 0 && cfg.delay_per_line == 0 {
                    port.write_all(&d).and_then(|_| port.flush())
                } else {
                    let mut r = Ok(());
                    for &b in &d {
                        r = port.write_all(&[b]).and_then(|_| port.flush());
                        if r.is_err() {
                            break;
                        }
                        if cfg.delay_per_char > 0 {
                            std::thread::sleep(Duration::from_millis(cfg.delay_per_char as u64));
                        }
                        if b == 0x0D && cfg.delay_per_line > 0 {
                            std::thread::sleep(Duration::from_millis(cfg.delay_per_line as u64));
                        }
                    }
                    r
                };
                shared.pending_out.fetch_sub(n, Ordering::Relaxed);
                match r {
                    Ok(()) => {
                        shared.bytes_out.fetch_add(n, Ordering::Relaxed);
                    }
                    Err(e) if e.kind() == std::io::ErrorKind::TimedOut => {}
                    Err(_) => break,
                }
            }
            Out::Ctl(Ctl::Close) => break,
            Out::Ctl(Ctl::Break) => {
                let _ = port.set_break();
                std::thread::sleep(Duration::from_millis(cfg.break_ms as u64));
                let _ = port.clear_break();
            }
            Out::Ctl(Ctl::Dtr(on)) => {
                let _ = port.write_data_terminal_ready(on);
            }
            Out::Ctl(Ctl::Rts(on)) => {
                let _ = port.write_request_to_send(on);
            }
            Out::Ctl(Ctl::ResetPort) => {
                let _ = port.clear(ClearBuffer::All);
            }
            Out::Ctl(Ctl::Serial(new)) => {
                let _ = port.set_baud_rate(new.baud);
                let _ = port.set_data_bits(if new.data_bits == 7 { DataBits::Seven } else { DataBits::Eight });
                let _ = port.set_parity(match new.parity {
                    Parity::Odd | Parity::Mark => serialport::Parity::Odd,
                    Parity::Even | Parity::Space => serialport::Parity::Even,
                    Parity::None => serialport::Parity::None,
                });
                let _ = port.set_stop_bits(if new.stop_bits == 2 { StopBits::Two } else { StopBits::One });
                let _ = port.set_flow_control(match new.flow {
                    Flow::XonXoff => FlowControl::Software,
                    Flow::RtsCts | Flow::DsrDtr => FlowControl::Hardware,
                    Flow::None => FlowControl::None,
                });
                shared.baud.store(new.baud, Ordering::SeqCst);
                cfg = new;
            }
            Out::Ctl(_) => {}
        }
    }
    shared.closed.store(true, Ordering::SeqCst);
    if let Ok(h) = reader {
        let _ = h.join();
    }
    shared.closed.store(false, Ordering::SeqCst);
    ev.closed(None);
}

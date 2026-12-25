use std::{
    ffi::c_int,
    iter,
    mem::{self, MaybeUninit},
    net::{Ipv4Addr, SocketAddr, SocketAddrV4},
    ptr,
};

use libc::{pid_t, proc_bsdinfo, proc_fdinfo};

use crate::proxy::{Client, THIS_MAC};

/// The app at `client`, the other end of a connection to this Mac, or `None` when it belongs to
/// another user, such as the system's own services.
///
/// Simulator apps are ordinary Mac processes that run from CoreSimulator's folders.
///
/// Android emulators have entrances of their own, so only their apps that bring their own proxy
/// setting end up here. An emulator is a single process, which does not tell its apps apart. Newer
/// ones share another process for their Wi-Fi, so the device stays empty while several of them run.
pub fn app_at(client: SocketAddr) -> Option<Client> {
    let SocketAddr::V4(client) = client else {
        return None;
    };
    all_pids().into_iter().find_map(|pid| {
        if !owns_tcp_address(pid, client) {
            return None;
        }
        let path = executable_path(pid)?;
        let is_emulator = is_emulator_path(&path) || is_emulator_wifi_path(&path);
        let (app, device) = if is_emulator {
            let emulator = if is_emulator_path(&path) {
                Some(pid)
            } else {
                let mut emulators = running_emulators();
                emulators.next().filter(|_| emulators.next().is_none())
            };
            let device = emulator.and_then(|pid| virtual_device(&arguments(pid)));
            ("Android".to_string(), device)
        } else if is_simulator_path(&path) {
            (app_name(&path), device_udid(pid))
        } else {
            (app_name(&path), Some(THIS_MAC.to_string()))
        };
        Some(Client {
            app,
            device: device.unwrap_or_default(),
            is_emulator,
        })
    })
}

pub fn is_emulator_running() -> bool {
    running_emulators().next().is_some()
}

fn running_emulators() -> impl Iterator<Item = pid_t> {
    all_pids()
        .into_iter()
        .filter(|pid| executable_path(*pid).is_some_and(|path| is_emulator_path(&path)))
}

fn is_emulator_path(path: &str) -> bool {
    path.contains("/emulator/qemu/")
}

fn is_emulator_wifi_path(path: &str) -> bool {
    path.ends_with("/emulator/netsimd")
}

/// The name of the virtual device in the arguments of an emulator: `-avd name` or `@name`.
fn virtual_device(arguments: &[u8]) -> Option<String> {
    let mut arguments = arguments
        .split(|byte| *byte == 0)
        .map(String::from_utf8_lossy);
    while let Some(argument) = arguments.next() {
        if argument == "-avd" {
            return arguments.next().map(Into::into);
        }
        if let Some(name) = argument.strip_prefix('@') {
            return Some(name.to_string());
        }
    }
    None
}

/// The simulator that a process runs in. The system's own processes run from a folder that all
/// simulators share, but the one that started them was called with a file of its simulator.
fn device_udid(pid: pid_t) -> Option<String> {
    iter::successors(Some(pid), |pid| parent(*pid))
        .find_map(|pid| udid_in(&String::from_utf8_lossy(&arguments(pid))).map(str::to_string))
}

fn udid_in(text: &str) -> Option<&str> {
    let (_, rest) = text.split_once("/CoreSimulator/Devices/")?;
    rest.split('/').next()
}

/// Apps live in a device's folder, and system processes such as Safari's in the runtime's.
fn is_simulator_path(path: &str) -> bool {
    path.contains("/CoreSimulator/")
}

fn app_name(path: &str) -> String {
    // Older runtimes are inside Xcode.app, so only what follows CoreSimulator's folder counts.
    let path = path.split_once("/CoreSimulator/").map_or(path, |it| it.1);
    if let Some(name) = path.split('/').find_map(|it| it.strip_suffix(".app")) {
        return name.to_string();
    }
    match path.rsplit('/').next().unwrap_or(path) {
        // Loads pages for Safari and for every app's web views.
        "com.apple.WebKit.Networking" => "Safari & web views".to_string(),
        name => name.to_string(),
    }
}

fn all_pids() -> Vec<pid_t> {
    // SAFETY: without a buffer the call only returns how many processes there are.
    let count = unsafe { libc::proc_listallpids(ptr::null_mut(), 0) };
    // Leave room for processes that start before the next call.
    let mut pids: Vec<pid_t> = vec![0; count.max(0) as usize + 64];
    // SAFETY: the buffer is as large as the size passed along with it.
    let count =
        unsafe { libc::proc_listallpids(pids.as_mut_ptr().cast(), byte_size(&pids) as c_int) };
    pids.truncate(count.max(0) as usize);
    pids
}

fn executable_path(pid: pid_t) -> Option<String> {
    let mut path = vec![0_u8; libc::PROC_PIDPATHINFO_MAXSIZE as usize];
    // SAFETY: the buffer is as large as the size passed along with it.
    let length = unsafe { libc::proc_pidpath(pid, path.as_mut_ptr().cast(), path.len() as u32) };
    path.truncate(length.max(0) as usize);
    String::from_utf8(path).ok().filter(|path| !path.is_empty())
}

fn parent(pid: pid_t) -> Option<pid_t> {
    let mut info = MaybeUninit::<proc_bsdinfo>::uninit();
    let size = mem::size_of_val(&info) as c_int;
    // SAFETY: the buffer is as large as the size passed along with it.
    let written = unsafe {
        libc::proc_pidinfo(
            pid,
            libc::PROC_PIDTBSDINFO,
            0,
            info.as_mut_ptr().cast(),
            size,
        )
    };
    // SAFETY: the call says that it filled the whole buffer.
    let info = (written == size).then(|| unsafe { info.assume_init() })?;
    // Process 1 starts everything else.
    (info.pbi_ppid > 1).then_some(info.pbi_ppid as pid_t)
}

/// The executable, the arguments and the environment that a process was started with, as far as
/// macOS tells them.
fn arguments(pid: pid_t) -> Vec<u8> {
    let mut name = [libc::CTL_KERN, libc::KERN_PROCARGS2, pid];
    // As much as macOS allows.
    let mut arguments = vec![0_u8; 1 << 20];
    let mut size = arguments.len();
    // SAFETY: the name and the buffer are as large as the sizes passed along with them.
    let result = unsafe {
        libc::sysctl(
            name.as_mut_ptr(),
            name.len() as u32,
            arguments.as_mut_ptr().cast(),
            &mut size,
            ptr::null_mut(),
            0,
        )
    };
    arguments.truncate(if result == 0 { size } else { 0 });
    arguments
}

/// Whether one of the process's connections starts at `address`.
fn owns_tcp_address(pid: pid_t, address: SocketAddrV4) -> bool {
    open_files(pid)
        .into_iter()
        .filter(|file| file.proc_fdtype == libc::PROX_FDTYPE_SOCKET as u32)
        .any(|file| local_tcp_address(pid, file.proc_fd) == Some(address))
}

fn open_files(pid: pid_t) -> Vec<proc_fdinfo> {
    let list = |buffer, size| {
        // SAFETY: both callers pass the size of the buffer, which is zero for a null one.
        unsafe { libc::proc_pidinfo(pid, libc::PROC_PIDLISTFDS, 0, buffer, size) }
    };
    let entry_size = mem::size_of::<proc_fdinfo>();
    let size = list(ptr::null_mut(), 0);
    let empty = proc_fdinfo {
        proc_fd: 0,
        proc_fdtype: 0,
    };
    let mut files = vec![empty; size.max(0) as usize / entry_size];
    let size = list(files.as_mut_ptr().cast(), byte_size(&files) as c_int);
    files.truncate(size.max(0) as usize / entry_size);
    files
}

/// Reads the `socket_fdinfo` of `<sys/proc_info.h>`, which the libc crate does not declare.
///
/// The IP address matters too: a connection to the internet can have the same port.
fn local_tcp_address(pid: pid_t, fd: i32) -> Option<SocketAddrV4> {
    const PROC_PIDFDSOCKETINFO: c_int = 3;
    const SIZE: usize = 792;
    const KIND_OFFSET: usize = 256;
    const KIND_TCP: i32 = 2;
    const LOCAL_PORT_OFFSET: usize = 268;
    /// Where the IPv4 address is. Before it is room for the rest of an IPv6 address.
    const LOCAL_IP_OFFSET: usize = 324;

    let mut info = [0_u8; SIZE];
    // SAFETY: the buffer is as large as the size passed along with it.
    let size = unsafe {
        libc::proc_pidfdinfo(
            pid,
            fd,
            PROC_PIDFDSOCKETINFO,
            info.as_mut_ptr().cast(),
            SIZE as c_int,
        )
    };
    let kind = i32::from_ne_bytes(info[KIND_OFFSET..KIND_OFFSET + 4].try_into().unwrap());
    if size != SIZE as c_int || kind != KIND_TCP {
        return None;
    }
    let ip: [u8; 4] = info[LOCAL_IP_OFFSET..LOCAL_IP_OFFSET + 4]
        .try_into()
        .unwrap();
    // The port is in network byte order at the start of a wider field.
    let port = u16::from_be_bytes([info[LOCAL_PORT_OFFSET], info[LOCAL_PORT_OFFSET + 1]]);
    Some(SocketAddrV4::new(Ipv4Addr::from(ip), port))
}

fn byte_size<T>(items: &[T]) -> usize {
    mem::size_of_val(items)
}

#[cfg(test)]
mod tests {
    use std::{
        net::{TcpListener, TcpStream},
        process,
    };

    use super::*;

    #[test]
    fn finds_the_process_behind_a_connection() {
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let client = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
        let (_server, client_addr) = listener.accept().unwrap();
        let SocketAddr::V4(address) = client_addr else {
            panic!("expected an IPv4 address");
        };
        let pid = process::id() as pid_t;

        assert!(all_pids().contains(&pid));
        assert!(owns_tcp_address(pid, address));
        let elsewhere = SocketAddrV4::new(Ipv4Addr::new(192, 168, 1, 20), address.port());
        assert!(!owns_tcp_address(pid, elsewhere));
        assert_eq!(app_at(client_addr).unwrap().device, THIS_MAC);

        drop(client);
        assert!(!owns_tcp_address(pid, address));
    }

    #[test]
    fn finds_the_simulator_in_the_arguments_of_a_parent() {
        let plist = "/Library/Developer/CoreSimulator/Devices/A-1/data/var/run/bootstrap.plist";
        let mut child = process::Command::new("/bin/sh")
            .args(["-c", "/bin/sleep 5; :", plist])
            .spawn()
            .unwrap();
        let sleep = iter::repeat_with(all_pids)
            .take(1_000)
            .flatten()
            .find(|pid| parent(*pid) == Some(child.id() as pid_t))
            .unwrap();
        let udid = device_udid(sleep);
        child.kill().unwrap();
        // SAFETY: only sends a signal to the process that this test started.
        unsafe { libc::kill(sleep, libc::SIGKILL) };
        child.wait().unwrap();

        assert_eq!(udid.as_deref(), Some("A-1"));
        assert_eq!(device_udid(process::id() as pid_t), None);
    }

    #[test]
    fn finds_the_virtual_device_of_an_emulator() {
        let path = "/Users/me/Library/Android/sdk/emulator/qemu/darwin-aarch64/qemu-system-aarch64";
        assert!(is_emulator_path(path));
        assert!(!is_simulator_path(path));
        let wifi = "/Users/me/Library/Android/sdk/emulator/netsimd";
        assert!(is_emulator_wifi_path(wifi));
        assert!(!is_emulator_path(wifi));

        let name = |arguments: &str| virtual_device(format!("{path}\0{arguments}").as_bytes());
        assert_eq!(
            name("-netdelay\0none\0-avd\0Pixel_9_Pro\0-qt-hide-window\0HOME=/"),
            Some("Pixel_9_Pro".to_string())
        );
        assert_eq!(name("@Pixel_9"), Some("Pixel_9".to_string()));
        assert_eq!(name("-version"), None);
    }

    #[test]
    fn names_the_app() {
        let device = "/Users/me/Library/Developer/CoreSimulator/Devices/A-1/data/Containers/Bundle";
        let runtime = "/Applications/Xcode.app/Contents/CoreSimulator/iOS.simruntime/RuntimeRoot";

        assert_eq!(app_name(&format!("{device}/My App.app/My App")), "My App");
        assert_eq!(
            app_name(&format!("{device}/Shop.app/PlugIns/Widget.appex/Widget")),
            "Shop"
        );
        assert_eq!(app_name(&format!("{runtime}/usr/libexec/apsd")), "apsd");
        assert_eq!(
            app_name(&format!("{runtime}/XPC/com.apple.WebKit.Networking")),
            "Safari & web views"
        );
        let helper = "Contents/Frameworks/Helper.app/Contents/MacOS/Helper";
        assert_eq!(
            app_name(&format!("/Applications/Shop.app/{helper}")),
            "Shop"
        );
    }

    #[test]
    fn recognizes_simulator_processes() {
        assert!(is_simulator_path(
            "/Users/me/Library/Developer/CoreSimulator/Devices/A-1/data/Containers/Bundle/Application/B-2/App.app/App"
        ));
        assert!(is_simulator_path(
            "/private/var/run/com.apple.security.cryptexd/mnt/iOS_23F77/Library/Developer/CoreSimulator/Profiles/Runtimes/iOS 26.5.simruntime/Contents/Resources/RuntimeRoot/usr/libexec/nsurlsessiond"
        ));
        assert!(!is_simulator_path(
            "/Applications/Safari.app/Contents/MacOS/Safari"
        ));
        assert!(!is_simulator_path(
            "/Library/Developer/PrivateFrameworks/CoreSimulator.framework/Versions/A/XPCServices/com.apple.CoreSimulator.CoreSimulatorService.xpc/Contents/MacOS/com.apple.CoreSimulator.CoreSimulatorService"
        ));
    }
}

use std::{
    ffi::OsString,
    io,
    process::{Command, Stdio},
};

pub const ARGUMENT: &str = "--conch-kube-forward-guard";

pub fn helper_mode() -> Option<i32> {
    let mut args = std::env::args_os().skip(1);
    if args.next().as_deref() != Some(std::ffi::OsStr::new(ARGUMENT)) {
        return None;
    }
    let Some(program) = args.next() else {
        return Some(2);
    };
    let args: Vec<OsString> = args.collect();
    if std::path::Path::new(&program).file_name() != Some(std::ffi::OsStr::new("kubectl"))
        || !args.iter().any(|arg| arg == "port-forward")
        || !args.iter().any(|arg| arg == "--address=127.0.0.1")
    {
        return Some(2);
    }
    Some(supervise(Command::new(program).args(args)))
}

fn supervise(command: &mut Command) -> i32 {
    // The helper and its kubectl child own this group; never signal a caller's group.
    let pid = unsafe { libc::getpid() };
    if pid < 2 || unsafe { libc::getpgrp() } != pid {
        return 2;
    }
    let mut child = match command.stdin(Stdio::null()).spawn() {
        Ok(child) => child,
        Err(error) => {
            eprintln!("Unable to start port forwarding: {error}");
            return 1;
        }
    };
    loop {
        match child.try_wait() {
            Ok(Some(status)) => return status.code().unwrap_or(1),
            Ok(None) => {}
            Err(_) => break,
        }
        // Only Conch keeps the pipe's write end: EOF also covers SIGKILL and crashes.
        let mut pipe = libc::pollfd {
            fd: 0,
            events: libc::POLLIN,
            revents: 0,
        };
        let ready = unsafe { libc::poll(&mut pipe, 1, 250) };
        if ready > 0 {
            break;
        }
        if ready < 0 && io::Error::last_os_error().kind() != io::ErrorKind::Interrupted {
            break;
        }
    }
    unsafe {
        libc::kill(-pid, libc::SIGKILL);
    }
    1
}

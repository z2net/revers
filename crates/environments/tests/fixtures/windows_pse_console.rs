use std::io::{self, Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::path::Path;
use std::process::Command;
use std::time::Duration;
use std::{env, fs, thread};

fn main() -> io::Result<()> {
    if env::args_os().next().is_some_and(|path| {
        Path::new(&path).file_stem().is_some_and(|name| name == "profile-import-canary")
    }) {
        let executable = env::current_exe()?;
        if executable.with_extension("canary").is_file() {
            return fs::write(executable.with_extension("started"), b"profile canary started");
        }
    }
    let args: Vec<_> = env::args().skip(1).collect();
    match args.first().map(String::as_str) {
        Some("io") => check_io(&args[1..]),
        Some("exit") => {
            println!("console fixture completed");
            Ok(())
        }
        Some("tree") => {
            let mut child = Command::new(env::current_exe()?).arg("descendant").spawn()?;
            child.wait()?;
            Ok(())
        }
        Some("descendant") => {
            println!("descendant ready");
            io::stdout().flush()?;
            loop {
                thread::park();
            }
        }
        _ => Err(io::Error::other("Expected a Windows PSE fixture mode")),
    }
}

fn check_io(args: &[String]) -> io::Result<()> {
    let [peer, outside, ungranted, timeout, unicode, quote, empty] = args else {
        return Err(io::Error::other("Unexpected Windows PSE fixture argument count"));
    };
    assert_eq!(unicode, "гость 🧪");
    assert_eq!(quote, "say \"x\" \\");
    assert_eq!(empty, "");
    let cwd = env::current_dir()?;
    assert_eq!(cwd.file_name().and_then(|name| name.to_str()), Some("work"));
    assert_eq!(fs::read("selected.txt")?, b"selected bytes");
    assert!(fs::write("selected.txt", b"modified").is_err());
    assert!(fs::File::open(ungranted).is_err());
    assert!(fs::OpenOptions::new().create_new(true).write(true).open(outside).is_err());
    assert!(env::var_os("REVERS_PSE_TEST_HOST_SENTINEL").is_none());
    let output = env::var_os("REVERS_OUTPUT").expect("Expected the session result directory");
    let input = env::var_os("REVERS_INPUT").expect("Expected the session input directory");
    let temp_root = Path::new(&input).parent().unwrap().join("control").join("temp");
    let temp = env::var_os("TEMP").expect("Expected the session temporary directory");
    // PSEC may redirect these variables to specific per-sandbox directories within the scoped root.
    for key in ["TEMP", "TMP", "LOCALAPPDATA"] {
        let value = env::var_os(key).expect("Expected an explicit session directory");
        assert!(Path::new(&value).starts_with(&temp_root), "{key} must remain within the session's temporary directory");
    }
    fs::create_dir_all(&temp).map_err(|error| io::Error::other(format!("Create the scoped TEMP directory: {error}")))?;
    let temp_root = fs::canonicalize(temp_root)?;
    for key in ["TEMP", "TMP", "LOCALAPPDATA"] {
        let value = fs::canonicalize(env::var_os(key).unwrap())?;
        assert!(value.starts_with(&temp_root), "{key} must resolve within the session's temporary directory");
    }
    fs::write(Path::new(&output).join("result.txt"), b"result marker")?;
    let temp_file = Path::new(&temp).join("scratch.txt");
    fs::write(&temp_file, b"temporary marker")?;
    assert_eq!(fs::read(temp_file)?, b"temporary marker");

    let peer = peer.parse::<SocketAddr>().expect("Expected a fixture socket address");
    assert!(peer.ip().is_loopback());
    let timeout = Duration::from_millis(timeout.parse().expect("Expected the approved timeout"));
    assert!(TcpStream::connect_timeout(&peer, timeout).is_err());

    let mut input = Vec::new();
    io::stdin().read_to_end(&mut input)?;
    assert_eq!(input, [0, 0x80, 0xff]);
    io::stdout().write_all(b"stdout\x00\xff")?;
    io::stderr().write_all(b"stderr\x00\xfe")?;
    io::stdout().flush()?;
    io::stderr().flush()?;
    std::process::exit(37);
}

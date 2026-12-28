//! Where the apps' `eprintln!` goes: through a pipe into the log file.
//! Straight into the file, a full disk would fail each of them, and a failed
//! `eprintln!` panics whatever thread it is on.

use std::fs::File;
use std::io::{PipeWriter, Read, Write};

/// A pipe whose far end writes into `file`, or drops what can't be written.
pub fn into(mut file: File) -> std::io::Result<PipeWriter> {
    let (mut from, to) = std::io::pipe()?;
    std::thread::Builder::new().name("log".into()).spawn(move || {
        let mut part = [0; 4096];
        while let Ok(read @ 1..) = from.read(&mut part) {
            let _ = file.write_all(&part[..read]);
        }
    })?;
    Ok(to)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_file_that_takes_nothing_fails_no_writer() {
        let path = std::env::temp_dir().join(format!("tonearm-log-{}", std::process::id()));
        std::fs::write(&path, "").unwrap();
        // Open for reading only: every write to it fails, as on a full disk.
        let mut to = into(File::open(&path).unwrap()).unwrap();
        for _ in 0..100 {
            to.write_all(&[b'x'; 4096]).unwrap();
        }
        std::fs::remove_file(&path).unwrap();
    }
}

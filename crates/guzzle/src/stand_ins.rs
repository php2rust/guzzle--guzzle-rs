//! Stand-ins for PHP functions that php-value does not have yet. They move
//! to php2rust/compatibility-tools; until then they are private to this
//! crate and only here:
//!
//! - `usleep`: `usleep()`;
//! - `gethostname`: `gethostname()`;
//! - `stdout`: `STDOUT`, the stream `php://stdout`.
//!
//! Closures that throw, `is_callable()` and calling a value are in
//! [`php`](crate::php), which is public: callers make handlers with them.
//!
//! Upstream: none

use std::io::{self, Write as _};
use std::sync::LazyLock;
use std::thread;
use std::time::Duration;

use php2rs_compatibility_tools::value::stream::{CustomStream, Resource, warn_custom};
use php2rs_compatibility_tools::value::{PhpArray, PhpString, Thrown, Value};

/// `gethostname()`.
pub fn gethostname() -> PhpString {
    PhpString::from(gethostname::gethostname().as_encoded_bytes())
}

/// `usleep($microseconds)`; nothing for zero or less.
pub fn usleep(microseconds: i64) {
    if let Ok(microseconds) = u64::try_from(microseconds)
        && microseconds > 0
    {
        thread::sleep(Duration::from_micros(microseconds));
    }
}

/// The stream `php://stdout` on a pipe.
struct Stdout {
    position: i64,
}

impl Stdout {
    /// Reading from a stream that is open for writing only.
    fn refuse_read() {
        warn_custom("Read of 8192 bytes failed with errno=9 Bad file descriptor".to_owned());
    }
}

impl CustomStream for Stdout {
    fn read(&mut self, _length: usize) -> Result<Option<Vec<u8>>, Thrown> {
        Self::refuse_read();
        Ok(None)
    }

    fn write(&mut self, data: &[u8]) -> Result<Option<i64>, Thrown> {
        let mut stdout = io::stdout().lock();
        if stdout
            .write_all(data)
            .and_then(|()| stdout.flush())
            .is_err()
        {
            return Ok(None);
        }
        let written = data.len().try_into().unwrap_or(i64::MAX);
        self.position = self.position.saturating_add(written);
        Ok(Some(written))
    }

    fn eof(&mut self) -> Result<bool, Thrown> {
        Ok(false)
    }

    fn tell(&mut self) -> Option<i64> {
        Some(self.position)
    }

    fn seek(&mut self, _offset: i64, _whence: i64) -> Result<i64, Thrown> {
        Ok(-1)
    }

    fn contents(&mut self, _length: Option<usize>) -> Result<Option<Vec<u8>>, Thrown> {
        Self::refuse_read();
        Ok(Some(Vec::new()))
    }

    fn meta_data(&mut self) -> PhpArray {
        [
            ("timed_out", Value::Bool(false)),
            ("blocked", Value::Bool(true)),
            ("eof", Value::Bool(false)),
            ("wrapper_type", Value::from("PHP")),
            ("stream_type", Value::from("STDIO")),
            ("mode", Value::from("wb")),
            ("unread_bytes", Value::Int(0)),
            ("seekable", Value::Bool(false)),
            ("uri", Value::from("php://stdout")),
        ]
        .into_iter()
        .collect()
    }

    fn flush(&mut self) -> Result<bool, Thrown> {
        Ok(true)
    }
}

/// PHP's `STDOUT`.
pub fn stdout() -> Resource {
    static STDOUT: LazyLock<Resource> = LazyLock::new(|| Resource::custom(Stdout { position: 0 }));
    STDOUT.clone()
}

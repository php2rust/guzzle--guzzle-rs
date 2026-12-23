//! Port of Env.php: configuration from the process environment.
//!
//! Upstream reads `$_SERVER` first, which the command line fills from the
//! environment, so this reads the environment.
//!
//! Upstream: guzzlehttp/guzzle src/Env.php

use php_value::PhpString;
use php_value::env::getenv;

/// `Env::get($name)`.
pub fn get(name: &str) -> Option<PhpString> {
    getenv(name.as_bytes())
}

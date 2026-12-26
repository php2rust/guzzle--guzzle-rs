//! Port of Env.php: configuration from the process environment.
//!
//! Upstream reads `$_SERVER` first, which the command line fills from the
//! environment, so this reads the environment.
//!
//! Upstream: guzzlehttp/guzzle src/Env.php

use php2rs_compatibility_tools::value::PhpString;
use php2rs_compatibility_tools::value::env::getenv;

/// `Env::get($name)`.
pub fn get(name: &str) -> Option<PhpString> {
    getenv(name.as_bytes())
}

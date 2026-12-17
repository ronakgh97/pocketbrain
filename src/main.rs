mod parser;
mod network;

use std::string::ToString;
use std::sync::LazyLock;

static USERNAME: LazyLock<String> = LazyLock::new(|| match std::env::var("SHOWDOWN_USERNAME") {
    Ok(username) => username.trim().to_string(),
    Err(e) => {
        eprintln!("[ERROR] USERNAME environment variable not set: {:?}", e);
        std::process::exit(1);
    }
});
static PASSWORD: LazyLock<String> = LazyLock::new(|| match std::env::var("SHOWDOWN_PASSWORD") {
    Ok(password) => password.trim().to_string(),
    Err(e) => {
        eprintln!("[ERROR] PASSWORD environment variable not set: {:?}", e);
        std::process::exit(1);
    }
});

fn main() {}

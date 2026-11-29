use std::process::Command;

fn main() {
    println!("cargo:rerun-if-changed=.git/HEAD");

    let sha = match Command::new("git")
        .args(["rev-parse", "--short", "HEAD"])
        .output()
    {
        Ok(output) if output.status.success() => {
            String::from_utf8_lossy(&output.stdout).trim().to_string()
        }
        _ => String::new(),
    };
    let sha = if sha.is_empty() { "unknown" } else { &sha };
    println!("cargo:rustc-env=DEFI_GIT_SHA={sha}");
}

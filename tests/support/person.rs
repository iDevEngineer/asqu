//! Only integration tests need a simulated keyboard and device. Never build
//! this entry point for a normal install or use it outside a throwaway project.
#[cfg(debug_assertions)]
mod cli {
    include!("../../src/main.rs");

    pub fn run() -> anyhow::Result<()> {
        main()
    }
}

#[cfg(debug_assertions)]
fn main() -> anyhow::Result<()> {
    let cwd = std::env::current_dir()?.canonicalize()?;
    let temp = std::env::temp_dir().canonicalize()?;
    let root = asqu::Store::find_root(&cwd).unwrap_or_else(|| cwd.clone());
    let home = std::path::PathBuf::from(std::env::var_os("ASQU_HOME").context("missing test home")?);
    let home_parent = home
        .ancestors()
        .find(|path| path.exists())
        .context("missing temporary home")?;
    for path in [&cwd, &root, &home_parent.canonicalize()?] {
        let scratch = path
            .strip_prefix(&temp)?
            .components()
            .next()
            .context("missing test folder")?;
        anyhow::ensure!(
            scratch.as_os_str().to_string_lossy().starts_with(".tmp"),
            "only for temporary test projects"
        );
    }
    asqu::platform::set_test_device(|_| Ok(()));
    cli::run()
}

#[cfg(debug_assertions)]
use anyhow::Context;

#[cfg(not(debug_assertions))]
fn main() {
    panic!("only for debug integration tests");
}

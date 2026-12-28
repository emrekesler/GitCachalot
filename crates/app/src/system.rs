//! What the app touches outside its window and the repositories: settings folder, keychain, browser, folder
//! picker and the addresses of the online services. Tests get stand-ins for all of them, so they never read
//! the developer's settings or credentials, open a window or use the network.

#[cfg(test)]
pub use fake::*;
#[cfg(not(test))]
pub use real::*;

#[cfg(not(test))]
mod real {
    use std::path::{Path, PathBuf};
    use std::sync::atomic::{AtomicBool, Ordering};

    pub use crate::profile::{read_token, store_token};
    pub use dirs::{cache_dir, config_dir, home_dir};

    pub fn github_api() -> String {
        "https://api.github.com".into()
    }

    pub fn bitbucket_api() -> String {
        "https://api.bitbucket.org/2.0".into()
    }

    pub fn gravatar() -> String {
        "https://gravatar.com".into()
    }

    /// The sign-in service.
    pub fn auth() -> String {
        "https://gitcachalot.emrekesler.com.tr/auth".into()
    }

    pub fn pick_folder(title: &str) -> Option<PathBuf> {
        rfd::FileDialog::new().set_title(title).pick_folder()
    }

    pub fn pick_file(title: &str, start: &Path) -> Option<PathBuf> {
        rfd::FileDialog::new().set_title(title).set_directory(start).pick_file()
    }

    /// Starts in the folder the system remembers from last time.
    pub fn pick_patch(title: &str) -> Option<PathBuf> {
        rfd::FileDialog::new().set_title(title).add_filter("Patch", &["patch", "diff"]).pick_file()
    }

    /// Where to save a patch; the system asks before a file is replaced.
    pub fn save_patch(title: &str, name: &str) -> Option<PathBuf> {
        rfd::FileDialog::new().set_title(title).set_file_name(name).add_filter("Patch", &["patch"]).save_file()
    }

    /// Opens an address, file or folder with the system's default app, without a shell parsing it.
    pub fn open(target: &str) -> Result<(), String> {
        #[cfg(windows)]
        let cmd = std::process::Command::new("rundll32").args(["url.dll,FileProtocolHandler", target]).spawn();
        #[cfg(target_os = "macos")]
        let cmd = std::process::Command::new("open").arg(target).spawn();
        #[cfg(all(unix, not(target_os = "macos")))]
        let cmd = std::process::Command::new("xdg-open").arg(target).spawn();
        cmd.map(|_| ()).map_err(|e| e.to_string())
    }

    static RESTART: AtomicBool = AtomicBool::new(false);

    /// Starts the app again once this one has ended and saved everything.
    pub fn restart_after_exit() {
        RESTART.store(true, Ordering::SeqCst);
    }

    /// The very last thing the app does.
    pub fn restart_if_asked() {
        if RESTART.load(Ordering::SeqCst) {
            let _ = std::process::Command::new(helper_exe()).spawn();
        }
    }

    /// The program git calls back as askpass and sequence editor: this app.
    pub fn helper_exe() -> PathBuf {
        std::env::current_exe().unwrap_or_default()
    }
}

#[cfg(test)]
mod fake {
    use std::collections::{HashMap, VecDeque};
    use std::path::{Path, PathBuf};
    use std::sync::{LazyLock, Mutex, MutexGuard};

    pub struct State {
        /// Stands in for the user's settings and cache folders.
        pub home: PathBuf,
        pub keychain: HashMap<String, String>,
        /// Everything the app asked the system to open, in order.
        pub opened: Vec<String>,
        /// How often the app asked to be started again.
        pub restarts: usize,
        /// Answers for the folder and file pickers; none left means the user cancelled.
        pub picks: VecDeque<PathBuf>,
        /// Address of the fake online services.
        pub server: String,
    }

    static STATE: LazyLock<Mutex<State>> = LazyLock::new(|| {
        Mutex::new(State {
            home: std::env::temp_dir().join(format!("gc-test-home-{}", std::process::id())),
            keychain: HashMap::new(),
            opened: Vec::new(),
            restarts: 0,
            picks: VecDeque::new(),
            // Nothing listens there: a test that needs a service starts one.
            server: "http://127.0.0.1:9".into(),
        })
    });

    pub fn state() -> MutexGuard<'static, State> {
        STATE.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub fn config_dir() -> Option<PathBuf> {
        Some(state().home.join("config"))
    }

    pub fn cache_dir() -> Option<PathBuf> {
        Some(state().home.join("cache"))
    }

    pub fn home_dir() -> Option<PathBuf> {
        Some(state().home.clone())
    }

    pub fn github_api() -> String {
        format!("{}/github", state().server)
    }

    pub fn bitbucket_api() -> String {
        format!("{}/bitbucket", state().server)
    }

    pub fn gravatar() -> String {
        state().server.clone()
    }

    pub fn auth() -> String {
        format!("{}/auth", state().server)
    }

    pub fn read_token(user: &str) -> Option<String> {
        state().keychain.get(user).cloned()
    }

    pub fn store_token(user: &str, token: &str) -> Result<(), String> {
        let keychain = &mut state().keychain;
        if token.is_empty() { keychain.remove(user) } else { keychain.insert(user.to_owned(), token.to_owned()) };
        Ok(())
    }

    pub fn pick_folder(_title: &str) -> Option<PathBuf> {
        state().picks.pop_front()
    }

    pub fn pick_file(_title: &str, _start: &Path) -> Option<PathBuf> {
        state().picks.pop_front()
    }

    pub fn pick_patch(_title: &str) -> Option<PathBuf> {
        state().picks.pop_front()
    }

    /// A folder as the answer keeps the suggested name.
    pub fn save_patch(_title: &str, name: &str) -> Option<PathBuf> {
        let to = state().picks.pop_front()?;
        Some(if to.is_dir() { to.join(name) } else { to })
    }

    pub fn restart_after_exit() {
        state().restarts += 1;
    }

    pub fn restart_if_asked() {}

    pub fn open(target: &str) -> Result<(), String> {
        state().opened.push(target.to_owned());
        Ok(())
    }

    /// The test program can't answer git like the app does, so a script fills in the rebase list instead.
    pub fn helper_exe() -> PathBuf {
        static SCRIPT: LazyLock<PathBuf> = LazyLock::new(|| {
            let path = std::env::temp_dir().join(format!("gc-test-editor-{}.sh", std::process::id()));
            std::fs::write(&path, format!("#!/bin/sh\ncat \"${}\" > \"$2\"\n", gc_git::TODO_ENV)).unwrap();
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
            }
            path
        });
        SCRIPT.clone()
    }
}

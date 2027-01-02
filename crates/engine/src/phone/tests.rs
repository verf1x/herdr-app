use super::*;

pub(super) struct Sandbox(pub(super) Home);
impl Sandbox {
    pub(super) fn new() -> Self {
        #[cfg(unix)]
        let dir = std::path::PathBuf::from("/tmp");
        #[cfg(windows)]
        let dir = std::env::temp_dir();
        Self(Home::at(dir.join(format!("hn-phone-{}", Uuid::new_v4()))).unwrap())
    }
}
impl Drop for Sandbox {
    fn drop(&mut self) {
        #[cfg(windows)]
        if let Ok(path) = self.0.engine()
            && let Some(short) = path.parent()
            && !short.starts_with(self.0.path())
        {
            let _ = std::fs::remove_dir_all(short);
        }
        let _ = std::fs::remove_dir_all(self.0.path());
    }
}

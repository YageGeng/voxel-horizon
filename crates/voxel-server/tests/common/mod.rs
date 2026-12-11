//! A writable operator model directory built from the shipped avatar assets.
use std::{
    fs,
    io::Write,
    path::{Path, PathBuf},
};
use zip::{ZipWriter, write::SimpleFileOptions};

pub struct ModelDirectory(pub PathBuf);

impl ModelDirectory {
    /// Builds a multi-chunk archive without duplicating the shipped assets in the repository.
    pub fn create() -> Self {
        let dir = std::env::temp_dir().join(format!(
            "ysm-test-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .expect("clock")
                .as_nanos()
        ));
        fs::create_dir(&dir).expect("fixture directory");
        let root = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../assets/ysm/default");
        let mut archive = ZipWriter::new(
            fs::File::create(dir.join("visitor.zip")).expect("zip"),
        );
        let mut folders = vec![root.clone()];
        while let Some(folder) = folders.pop() {
            for file in fs::read_dir(folder).expect("fixture files") {
                let path = file.expect("entry").path();
                if path.is_dir() {
                    folders.push(path);
                    continue;
                }
                archive
                    .start_file(
                        path.strip_prefix(&root)
                            .expect("asset")
                            .to_string_lossy(),
                        SimpleFileOptions::default()
                            .compression_method(zip::CompressionMethod::Stored),
                    )
                    .expect("zip entry");
                archive
                    .write_all(&fs::read(path).expect("asset bytes"))
                    .expect("zip bytes");
            }
        }
        archive.finish().expect("finish archive");
        Self(dir)
    }
}

impl Drop for ModelDirectory {
    /// Removes archives owned by this test.
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

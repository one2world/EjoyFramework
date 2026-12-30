use std::{fs, io::{self,Write}, path::Path, sync::atomic::{AtomicU64, Ordering}};

/// IDs are single, portable file names, never relative paths.
pub fn check_id(id: &str) -> io::Result<()> {
    if id.is_empty() || id.len()>220 || id.starts_with('.') || id.ends_with('.')
        || !id.chars().all(|c| c.is_alphanumeric() || matches!(c, '_' | '-' | '.')) {
        return Err(io::Error::new(io::ErrorKind::InvalidInput,"invalid recording identifier"));
    }
    Ok(())
}

/// Publish only complete files, including when more than one writer is active.
pub fn atomic_write(path: impl AsRef<Path>, bytes: impl AsRef<[u8]>) -> io::Result<()> {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let dest=path.as_ref();
    let tmp=dest.with_file_name(format!(".uprof-{}-{}.tmp",std::process::id(),NEXT.fetch_add(1,Ordering::Relaxed)));
    let mut file=fs::File::create_new(&tmp)?;
    let result=(|| {
        file.write_all(bytes.as_ref())?;
        file.sync_all()?;
        drop(file);
        fs::rename(&tmp,dest)
    })();
    if result.is_err(){let _=fs::remove_file(tmp);}
    result
}

#[test]
fn ids_stay_in_one_directory(){
    for id in ["", ".", "..", "a/b", "a\\b", "a:b", "a\n"] {assert!(check_id(id).is_err());}
    assert!(check_id("会话_1.2-demo").is_ok());
}

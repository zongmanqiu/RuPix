//! Windows 同目录原子替换的有界重试（杀软/索引器短时占用目标时别立刻放弃）。
//!
//! 只对可判定的瞬时占用错误重试；源文件保持完整，由调用方在最终失败时清理临时件。
//! 不在这里建立/持有锁：提交仍是单次或重试后的 rename。

use std::io;
use std::path::Path;
use std::time::Duration;

const RETRY_INITIAL_MS: u64 = 20;
const RETRY_MAX_MS: u64 = 200;
const RETRY_LIMIT: u32 = 8;

fn is_transient(error: &io::Error) -> bool {
    if error.kind() == io::ErrorKind::PermissionDenied
        || error.kind() == io::ErrorKind::ResourceBusy
    {
        return true;
    }
    // Windows: ERROR_ACCESS_DENIED(5) / ERROR_SHARING_VIOLATION(32) / ERROR_LOCK_VIOLATION(33)。
    matches!(error.raw_os_error(), Some(5 | 32 | 33))
}

fn retry_rename<F>(mut op: F) -> io::Result<()>
where
    F: FnMut() -> io::Result<()>,
{
    let mut delay_ms = RETRY_INITIAL_MS;
    let mut retries = 0u32;
    loop {
        match op() {
            Ok(()) => return Ok(()),
            Err(e) if is_transient(&e) && retries < RETRY_LIMIT => {
                retries += 1;
                std::thread::sleep(Duration::from_millis(delay_ms));
                delay_ms = (delay_ms * 2).min(RETRY_MAX_MS);
            }
            Err(e) => return Err(e),
        }
    }
}

/// 把已完整写好的同目录临时文件替换到目标；仅瞬态占用有界退避，最终失败原样返回。
pub fn rename_with_retry(from: &Path, to: &Path) -> io::Result<()> {
    retry_rename(|| std::fs::rename(from, to))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    #[test]
    fn transient_errors_are_retried_until_success() {
        let calls = Cell::new(0u32);
        let result = retry_rename(|| {
            calls.set(calls.get() + 1);
            if calls.get() < 3 {
                Err(io::Error::from_raw_os_error(32))
            } else {
                Ok(())
            }
        });
        assert!(result.is_ok());
        assert_eq!(calls.get(), 3);
    }

    #[test]
    fn non_transient_error_is_not_retried() {
        let calls = Cell::new(0u32);
        let result = retry_rename(|| {
            calls.set(calls.get() + 1);
            Err(io::Error::from_raw_os_error(2))
        });
        assert!(result.is_err());
        assert_eq!(calls.get(), 1, "文件不存在之类的硬错误不能靠重试掩盖");
    }

    #[test]
    fn retry_count_is_bounded() {
        let calls = Cell::new(0u32);
        let result = retry_rename(|| {
            calls.set(calls.get() + 1);
            Err(io::Error::from_raw_os_error(5))
        });
        assert!(result.is_err());
        assert_eq!(calls.get(), RETRY_LIMIT + 1, "首次 + 有界重试次数");
    }
}

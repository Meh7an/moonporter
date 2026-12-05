use std::{io, path::PathBuf};

/// Errors raised by MoonPorter library code.
///
/// Variants carry the data a caller needs to react or to explain the failure, never a
/// pre-formatted message. Binaries wrap these in `anyhow` and add context at their edges.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum SharedError {
    /// Reading or writing a file failed.
    #[error("I/O failed on {}", path.display())]
    Io {
        /// The file the operation was working on.
        path: PathBuf,
        /// The underlying operating system error.
        #[source]
        source: io::Error,
    },
}

#[cfg(test)]
mod tests {
    use std::error::Error as _;

    use super::*;

    fn fixture_io_error() -> SharedError {
        SharedError::Io {
            path: PathBuf::from("game.pak"),
            source: io::Error::new(io::ErrorKind::NotFound, "missing"),
        }
    }

    #[test]
    fn test_io_error_display_names_the_path() {
        assert_eq!(fixture_io_error().to_string(), "I/O failed on game.pak");
    }

    #[test]
    fn test_io_error_source_keeps_the_os_error() {
        let error = fixture_io_error();
        let source = error
            .source()
            .and_then(|source| source.downcast_ref::<io::Error>());
        assert!(matches!(
            source.map(io::Error::kind),
            Some(io::ErrorKind::NotFound)
        ));
    }

    #[test]
    fn test_shared_error_bounds_allow_anyhow_conversion() {
        fn assert_anyhow_compatible<T: std::error::Error + Send + Sync + 'static>() {}
        assert_anyhow_compatible::<SharedError>();
    }
}

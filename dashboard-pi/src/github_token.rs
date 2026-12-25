//! The read-only GitHub token `install.sh` stores for reading the private
//! repository's releases.

use crate::http::read_bounded_text;
use std::os::unix::fs::MetadataExt;
use std::path::Path;

const MAX_TOKEN_FILE_BYTES: u64 = 1024;

/// Only fine-grained tokens can be limited to reading one repository, so
/// anything else (such as a classic token) is refused.
const FINE_GRAINED_PREFIX: &str = "github_pat_";

/// Reads the token, refusing a file other users can access. Errors never
/// contain the file's contents.
pub fn read_github_token(path: &Path) -> Result<String, String> {
    let shown = path.display();
    let file = std::fs::File::open(path).map_err(|error| {
        format!("no readable GitHub token at {shown}: {error}; run install.sh to set one up")
    })?;
    let metadata = file
        .metadata()
        .map_err(|error| format!("{shown}: {error}"))?;
    if metadata.mode() & 0o077 != 0 {
        return Err(format!(
            "{shown} is accessible to other users; run: chmod 600 {shown}"
        ));
    }
    let text = read_bounded_text(file, MAX_TOKEN_FILE_BYTES)
        .map_err(|error| format!("{shown}: {error}"))?;
    let token = text.trim();
    let is_fine_grained = token.strip_prefix(FINE_GRAINED_PREFIX).is_some_and(|rest| {
        !rest.is_empty() && rest.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
    });
    if !is_fine_grained {
        return Err(format!(
            "{shown} does not hold a fine-grained GitHub token ({FINE_GRAINED_PREFIX}…)"
        ));
    }
    Ok(token.to_string())
}

/// What a refused GitHub request means for the stored token.
pub fn describe_github_status(status: u16) -> String {
    match status {
        401 => "GitHub rejected the token (HTTP 401): it has expired or was revoked; \
                run install.sh with --new-token"
            .to_string(),
        403 | 429 => format!(
            "GitHub refused the request (HTTP {status}): rate limit or missing token permission"
        ),
        404 => {
            "not found (HTTP 404): no release is published, or the token cannot read the repository"
                .to_string()
        }
        _ => format!("GitHub answered HTTP {status}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;
    use std::path::PathBuf;

    fn token_file(name: &str, contents: &str, mode: u32) -> PathBuf {
        let path =
            std::env::temp_dir().join(format!("pi-dashboard-token-{name}-{}", std::process::id()));
        std::fs::write(&path, contents).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(mode)).unwrap();
        path
    }

    #[test]
    fn reads_a_private_fine_grained_token() {
        let path = token_file("ok", "github_pat_11AB_cd\n", 0o600);
        assert_eq!(read_github_token(&path).unwrap(), "github_pat_11AB_cd");
    }

    #[test]
    fn refuses_a_token_file_other_users_can_read() {
        let path = token_file("open", "github_pat_11AB_cd\n", 0o640);
        assert!(read_github_token(&path).unwrap_err().contains("chmod 600"));
    }

    #[test]
    fn refuses_other_tokens_without_repeating_them() {
        for contents in ["", "ghp_classic", "github_pat_", "github_pat_a b"] {
            let path = token_file("bad", contents, 0o600);
            let error = read_github_token(&path).unwrap_err();
            assert!(error.contains("fine-grained"), "{error}");
            assert!(!error.contains("classic"), "{error}");
        }
    }

    #[test]
    fn a_missing_token_points_at_the_installer() {
        let error = read_github_token(Path::new("/nonexistent/github-token")).unwrap_err();
        assert!(error.contains("install.sh"), "{error}");
    }

    #[test]
    fn an_expired_token_and_a_missing_release_are_told_apart() {
        assert!(describe_github_status(401).contains("expired"));
        assert!(describe_github_status(404).contains("no release is published"));
    }
}

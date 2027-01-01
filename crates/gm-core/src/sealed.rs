//! Small secrets in a file that a passphrase protects, in the format of `age -p`.

use crate::error::{ErrorCode, GmError, Result};
use crate::secretstore::Secret;
use age::secrecy::SecretString;
use std::io::{Read, Write};

const HEADER: &[u8] = b"age-encryption.org/v1";
/// Shorter ones can be guessed by a program that has the file.
pub const SHORTEST: usize = 10;

/// Whether a file is encrypted with age.
pub fn is_sealed(content: &[u8]) -> bool {
    content.starts_with(HEADER)
}

fn phrase(p: &Secret) -> SecretString {
    SecretString::from(p.expose().to_owned())
}

pub fn seal(content: &[u8], passphrase: &Secret) -> Result<Vec<u8>> {
    if passphrase.expose().chars().count() < SHORTEST {
        return Err(
            GmError::new(ErrorCode::Usage, "the passphrase for the file is too short").hint(format!(
                "use at least {SHORTEST} characters, for example some random words"
            )),
        );
    }
    let failed = |e: &dyn std::fmt::Display| GmError::new(ErrorCode::Internal, "cannot encrypt the file").cause(e);
    let mut out = vec![];
    let mut w = age::Encryptor::with_user_passphrase(phrase(passphrase))
        .wrap_output(&mut out)
        .map_err(|e| failed(&e))?;
    w.write_all(content).map_err(|e| failed(&e))?;
    w.finish().map_err(|e| failed(&e))?;
    Ok(out)
}

pub fn open(content: &[u8], passphrase: &Secret) -> Result<Vec<u8>> {
    let wrong = |e: &dyn std::fmt::Display| {
        GmError::new(
            ErrorCode::AuthFailed,
            "the file cannot be decrypted with this passphrase",
        )
        .cause(e)
        .hint("the passphrase is wrong; nothing was changed, so try again")
    };
    let decryptor = age::Decryptor::new(content).map_err(|e| wrong(&e))?;
    let identity = age::scrypt::Identity::new(phrase(passphrase));
    let mut reader = decryptor
        .decrypt(std::iter::once(&identity as &dyn age::Identity))
        .map_err(|e| wrong(&e))?;
    let mut out = vec![];
    reader.read_to_end(&mut out).map_err(|e| wrong(&e))?;
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_right_passphrase_opens_the_file() {
        let phrase = Secret::new("correct horse battery");
        let sealed = seal(b"[enc]\ntype = crypt\n", &phrase).unwrap();
        assert!(is_sealed(&sealed));
        assert!(!sealed.windows(12).any(|w| w == b"type = crypt"));
        assert_eq!(open(&sealed, &phrase).unwrap(), b"[enc]\ntype = crypt\n");
        let e = open(&sealed, &Secret::new("another passphrase")).unwrap_err();
        assert_eq!(e.code, ErrorCode::AuthFailed);
        assert_eq!(seal(b"x", &Secret::new("short")).unwrap_err().code, ErrorCode::Usage);
    }
}

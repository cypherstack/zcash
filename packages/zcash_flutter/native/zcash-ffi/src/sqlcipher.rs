//! The cryptography of SQLCipher, from the RustCrypto crates.
//!
//! SQLCipher has none of its own. It usually takes OpenSSL's, which has to be
//! built from source for Windows and Android, and that needs Perl. So
//! `.cargo/config.toml` names [`zcash_ffi_sqlcipher_setup`] to it, on every
//! platform. There is what the file format of SQLCipher 4 uses, and no more:
//! AES-256-CBC, HMAC-SHA512 and PBKDF2 with HMAC-SHA512.

use std::ffi::{c_char, c_int, c_void};
use std::{ptr, slice};

use aes::cipher::{Block, BlockModeDecrypt, BlockModeEncrypt, KeyIvInit};
use aes::Aes256;
use hmac::{Hmac, KeyInit, Mac};
use rusqlite::ffi::{SQLITE_ERROR, SQLITE_OK};
use sha2::Sha512;

/// Fails the build when cargo has not read `.cargo/config.toml`. SQLCipher would
/// look for OpenSSL then.
const _: &str = env!("LIBSQLITE3_FLAGS", "run cargo in the zcash-ffi directory");

const KEY: usize = 32;
const BLOCK: usize = 16;
const TAG: usize = 64;

/// `SQLCIPHER_DECRYPT` and `SQLCIPHER_ENCRYPT`.
const DECRYPT: c_int = 0;
const ENCRYPT: c_int = 1;
/// `SQLCIPHER_HMAC_SHA512` and `SQLCIPHER_PBKDF2_HMAC_SHA512`.
const SHA512: c_int = 2;

/// Always null: there is no state to keep.
type Context = *mut c_void;
type Bytes = *const u8;

/// `struct sqlcipher_provider` of SQLCipher 4.21. The compiler cannot compare
/// the two, so `libsqlite3-sys/Cargo.toml` and a test pin the version.
#[repr(C)]
pub struct Provider {
    init: extern "C" fn() -> c_int,
    shutdown: extern "C" fn(),
    name: extern "C" fn(Context) -> *const c_char,
    add_random: extern "C" fn(Context, *const c_void, c_int) -> c_int,
    random: unsafe extern "C" fn(Context, *mut c_void, c_int) -> c_int,
    #[rustfmt::skip]
    hmac: unsafe extern "C" fn(Context, c_int, Bytes, c_int, Bytes, c_int, Bytes, c_int, *mut u8) -> c_int,
    #[rustfmt::skip]
    kdf: unsafe extern "C" fn(Context, c_int, Bytes, c_int, Bytes, c_int, c_int, c_int, *mut u8) -> c_int,
    #[rustfmt::skip]
    cipher: unsafe extern "C" fn(Context, c_int, Bytes, c_int, Bytes, Bytes, c_int, *mut u8) -> c_int,
    cipher_name: extern "C" fn(Context) -> *const c_char,
    key_size: extern "C" fn(Context) -> c_int,
    iv_size: extern "C" fn(Context) -> c_int,
    block_size: extern "C" fn(Context) -> c_int,
    hmac_size: extern "C" fn(Context, c_int) -> c_int,
    context_init: extern "C" fn(*mut Context) -> c_int,
    context_free: extern "C" fn(*mut Context) -> c_int,
    fips_status: extern "C" fn(Context) -> c_int,
    version: extern "C" fn(Context) -> *const c_char,
    next: *mut Provider,
}

/// Fills in the provider that SQLCipher allocates when SQLite starts.
///
/// # Safety
///
/// `provider` has to point to a `struct sqlcipher_provider` of SQLCipher 4.21.
#[no_mangle]
pub unsafe extern "C" fn zcash_ffi_sqlcipher_setup(provider: *mut Provider) -> c_int {
    provider.write(Provider {
        init,
        shutdown,
        name,
        add_random,
        random,
        hmac,
        kdf,
        cipher,
        cipher_name,
        key_size,
        iv_size: block_size,
        block_size,
        hmac_size,
        context_init: context,
        context_free: context,
        fips_status,
        version,
        next: ptr::null_mut(),
    });
    SQLITE_OK
}

extern "C" fn init() -> c_int {
    SQLITE_OK
}

extern "C" fn shutdown() {}

extern "C" fn context(_: *mut Context) -> c_int {
    SQLITE_OK
}

extern "C" fn name(_: Context) -> *const c_char {
    c"rustcrypto".as_ptr()
}

extern "C" fn version(_: Context) -> *const c_char {
    c"1".as_ptr()
}

extern "C" fn cipher_name(_: Context) -> *const c_char {
    c"aes-256-cbc".as_ptr()
}

extern "C" fn key_size(_: Context) -> c_int {
    KEY as c_int
}

extern "C" fn block_size(_: Context) -> c_int {
    BLOCK as c_int
}

extern "C" fn hmac_size(_: Context, algorithm: c_int) -> c_int {
    if algorithm == SHA512 {
        TAG as c_int
    } else {
        0
    }
}

extern "C" fn fips_status(_: Context) -> c_int {
    0
}

/// The operating system's generator, which `random` reads, takes no additions.
extern "C" fn add_random(_: Context, _: *const c_void, _: c_int) -> c_int {
    SQLITE_OK
}

// SQLCipher calls these with buffers of the sizes that it names.

unsafe fn bytes<'a>(data: Bytes, size: c_int) -> &'a [u8] {
    match usize::try_from(size) {
        Ok(size) if !data.is_null() => slice::from_raw_parts(data, size),
        _ => &[],
    }
}

unsafe extern "C" fn random(_: Context, out: *mut c_void, size: c_int) -> c_int {
    let Ok(size) = usize::try_from(size) else {
        return SQLITE_ERROR;
    };
    match getrandom::fill(slice::from_raw_parts_mut(out.cast(), size)) {
        Ok(()) => SQLITE_OK,
        Err(_) => SQLITE_ERROR,
    }
}

/// The tag of `data` followed by `more`, which are an encrypted page with its
/// IV, and the number of the page.
#[rustfmt::skip]
unsafe extern "C" fn hmac(
    _: Context, algorithm: c_int, key: Bytes, key_size: c_int,
    data: Bytes, data_size: c_int, more: Bytes, more_size: c_int, out: *mut u8,
) -> c_int {
    let Ok(mut mac) = Hmac::<Sha512>::new_from_slice(bytes(key, key_size)) else {
        return SQLITE_ERROR;
    };
    if algorithm != SHA512 || data.is_null() {
        return SQLITE_ERROR;
    }
    mac.update(bytes(data, data_size));
    mac.update(bytes(more, more_size));
    ptr::copy_nonoverlapping(mac.finalize().into_bytes().as_ptr(), out, TAG);
    SQLITE_OK
}

#[rustfmt::skip]
unsafe extern "C" fn kdf(
    _: Context, algorithm: c_int, pass: Bytes, pass_size: c_int,
    salt: Bytes, salt_size: c_int, rounds: c_int, key_size: c_int, key: *mut u8,
) -> c_int {
    let (Ok(rounds), Ok(key_size)) = (u32::try_from(rounds), usize::try_from(key_size)) else {
        return SQLITE_ERROR;
    };
    if algorithm != SHA512 || rounds == 0 {
        return SQLITE_ERROR;
    }
    pbkdf2::pbkdf2_hmac::<Sha512>(
        bytes(pass, pass_size), bytes(salt, salt_size), rounds, slice::from_raw_parts_mut(key, key_size),
    );
    SQLITE_OK
}

/// The pages are whole blocks, so there is no padding. `out` may be `data`.
#[rustfmt::skip]
unsafe extern "C" fn cipher(
    _: Context, mode: c_int, key: Bytes, key_size: c_int, iv: Bytes,
    data: Bytes, size: c_int, out: *mut u8,
) -> c_int {
    let Ok(size) = usize::try_from(size) else {
        return SQLITE_ERROR;
    };
    if key_size != KEY as c_int || size % BLOCK != 0 {
        return SQLITE_ERROR;
    }
    let (key, iv) = (&*key.cast::<[u8; KEY]>(), &*iv.cast::<[u8; BLOCK]>());
    ptr::copy(data, out, size);
    let (blocks, _) = Block::<Aes256>::slice_as_chunks_mut(slice::from_raw_parts_mut(out, size));
    match mode {
        ENCRYPT => cbc::Encryptor::<Aes256>::new(key.into(), iv.into()).encrypt_blocks(blocks),
        DECRYPT => cbc::Decryptor::<Aes256>::new(key.into(), iv.into()).decrypt_blocks(blocks),
        _ => return SQLITE_ERROR,
    }
    SQLITE_OK
}

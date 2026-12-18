use std::{
  fs::File,
  io::{self, Seek, SeekFrom, Write},
  os::fd::{IntoRawFd, OwnedFd, RawFd},
};

use crate::{Assets, Runtime, manager::AppManager, utils::assets::AssetKey};

use rustix::{
  fs::{MemfdFlags, SealFlags, fcntl_add_seals, memfd_create},
  io::Errno,
};

pub(crate) const ENV_VAR: &str = "TAURI_EMBEDDED_MEDIA";
const ALLOWED_PROTOCOLS_ENV_VAR: &str = "WEBKIT_GST_ALLOWED_URI_PROTOCOLS";
const MEDIA_EXTENSIONS: &[&str] = &[
  "mp4", "m4v", "m4a", "mov", "webm", "mkv", "ogg", "oga", "ogv", "opus", "mp3", "wav", "flac",
  "aac", "3gp",
];

pub(crate) fn is_media_key(key: &str) -> bool {
  let name = key.rsplit('/').next().unwrap_or(key);
  name.rsplit_once('.').is_some_and(|(_, ext)| {
    MEDIA_EXTENSIONS
      .iter()
      .any(|media| ext.eq_ignore_ascii_case(media))
  })
}

const MAGIC: &[u8; 8] = b"TAURIMED";
const VERSION: u32 = 1;

struct Header {
  count: u32,
  index_offset: u64,
  index_len: u64,
}

impl Header {
  const LEN: u64 = 32;

  fn to_bytes(&self) -> [u8; Self::LEN as usize] {
    let mut b = [0; Self::LEN as usize];
    b[..8].copy_from_slice(MAGIC);
    b[8..12].copy_from_slice(&VERSION.to_le_bytes());
    b[12..16].copy_from_slice(&self.count.to_le_bytes());
    b[16..24].copy_from_slice(&self.index_offset.to_le_bytes());
    b[24..32].copy_from_slice(&self.index_len.to_le_bytes());
    b
  }
}

struct IndexEntry {
  data_offset: u64,
  data_len: u64,
  key: String,
}

impl IndexEntry {
  fn write_to(&self, out: &mut Vec<u8>) {
    out.extend_from_slice(&self.data_offset.to_le_bytes());
    out.extend_from_slice(&self.data_len.to_le_bytes());
    out.extend_from_slice(&(self.key.len() as u32).to_le_bytes());
    out.extend_from_slice(self.key.as_bytes());
  }
}

pub(crate) fn write_media<W: Write + Seek, B: AsRef<[u8]>>(
  out: &mut W,
  it_media: impl IntoIterator<Item = (String, B)>,
) -> io::Result<u32> {
  out.write_all(&[0; Header::LEN as usize])?;
  let mut entries = Vec::new();
  let mut offset = Header::LEN;
  for (key, data) in it_media {
    let data = data.as_ref();
    out.write_all(data)?;
    entries.push(IndexEntry {
      data_offset: offset,
      data_len: data.len() as u64,
      key,
    });
    offset += data.len() as u64;
  }

  let mut index = Vec::new();
  entries.iter().for_each(|e| e.write_to(&mut index));
  out.write_all(&index)?;

  let header = Header {
    count: u32::try_from(entries.len()).map_err(io::Error::other)?,
    index_offset: offset,
    index_len: index.len() as u64,
  };
  out.seek(SeekFrom::Start(0))?;
  out.write_all(&header.to_bytes())?;
  out.seek(SeekFrom::End(0))?;
  Ok(header.count)
}

/// Creates a memfd, lets `fill` write it, then seals it read-only for good.
pub(crate) fn sealed_memfd(
  fill: impl FnOnce(&mut File) -> io::Result<u32>,
) -> io::Result<(OwnedFd, u32)> {
  let flags = MemfdFlags::CLOEXEC | MemfdFlags::ALLOW_SEALING;
  // Kernels before 6.3 reject NOEXEC_SEAL, which `vm.memfd_noexec=2` requires.
  let fd = match memfd_create(c"tauri-media", flags | MemfdFlags::NOEXEC_SEAL) {
    Err(Errno::INVAL) => memfd_create(c"tauri-media", flags)?,
    result => result?,
  };
  let mut file = File::from(fd);
  let count = fill(&mut file)?;
  fcntl_add_seals(
    &file,
    SealFlags::SHRINK | SealFlags::GROW | SealFlags::WRITE | SealFlags::SEAL,
  )?;
  Ok((file.into(), count))
}

/// Shares the media embedded in the frontend with the GStreamer plugin, which
/// plays them over `tauri://` in WebKit's web process. WebKit's processes
/// inherit the environment, so this must run before the Runtime is created.
///
/// Never fails the app.
pub(crate) fn setup<R: Runtime>(manager: &AppManager<R>) {
  // The plugin is only loaded for apps that enabled the asset protocol.
  let fd = if cfg!(feature = "protocol-asset") {
    share_medias(manager.assets.as_ref())
  } else {
    None
  };

  let Some(fd) = fd else {
    // Also cleared in case a parent process, such as another Tauri app, set it.
    // SAFETY: called before the runtime, and so before any other thread, is created.
    unsafe { std::env::remove_var(ENV_VAR) };
    return;
  };

  let path = format!("/proc/{}/fd/{fd}", std::process::id());
  // SAFETY: same as above.
  unsafe { std::env::set_var(ENV_VAR, path) };

  // Same as the `asset` allowlist in app.rs: without it WebKitGTK rejects
  // `tauri://` media before the plugin is ever asked.
  let allowed = std::env::var(ALLOWED_PROTOCOLS_ENV_VAR).unwrap_or_default();
  let already_listed = allowed
    .split(',')
    .any(|listed| listed.trim().eq_ignore_ascii_case("tauri"));
  if !already_listed {
    let allowed = if allowed.trim().is_empty() {
      "tauri".to_string()
    } else {
      format!("{allowed},tauri")
    };
    // SAFETY: same as above.
    unsafe { std::env::set_var(ALLOWED_PROTOCOLS_ENV_VAR, allowed) };
  }
}

/// Copies the embedded media into a sealed memfd and returns its fd, or `None`
/// when the app has no embedded media or the copy failed.
///
/// The fd is never closed: web processes open it for as long as the app runs.
fn share_medias<R: Runtime>(assets: &dyn Assets<R>) -> Option<RawFd> {
  // `iter()` yields compressed bytes for `EmbeddedAssets`: keep only the keys,
  // and let `get()` decompress the files one at a time while they are written.
  let keys: Vec<String> = Some(
    assets
      .iter()
      .filter(|(key, _)| is_media_key(key))
      .map(|(key, _)| key.into_owned())
      .collect::<Vec<_>>(),
  )
  .filter(|keys| !keys.is_empty())?;

  let it_media = keys.into_iter().filter_map(|key| {
    let Some(data) = assets.get(&AssetKey::from(key.as_str())) else {
      log::warn!("embedded media `{key}` could not be read, skipping it");
      return None;
    };
    Some((key, data))
  });

  match sealed_memfd(|file| write_media(file, it_media)) {
    Ok((fd, _count)) => Some(fd.into_raw_fd()),
    Err(error) => {
      log::warn!(
        "failed to share embedded media with GStreamer, `tauri://` audio and video will not play: {error}"
      );
      None
    }
  }
}

#[cfg(test)]
mod tests {
  use std::{io::Cursor, os::unix::fs::FileExt};

  use rustix::fs::fcntl_get_seals;

  use super::*;

  /// The shared contract: the plugin's tests parse these exact bytes.
  const HEADER_EXAMPLE: &[u8] = &[
    b'T', b'A', b'U', b'R', b'I', b'M', b'E', b'D', // magic
    1, 0, 0, 0, // version
    1, 0, 0, 0, // count
    35, 0, 0, 0, 0, 0, 0, 0, // index_offset
    26, 0, 0, 0, 0, 0, 0, 0, // index_len
    b'a', b'b', b'c', // content of /a.mp3
    32, 0, 0, 0, 0, 0, 0, 0, // data_offset
    3, 0, 0, 0, 0, 0, 0, 0, // data_len
    6, 0, 0, 0, // key_len
    b'/', b'a', b'.', b'm', b'p', b'3', // key
  ];

  fn media() -> [(String, &'static [u8]); 1] {
    [("/a.mp3".to_string(), b"abc")]
  }

  #[test]
  fn write_media_matches_golden() {
    let mut out = Cursor::new(Vec::new());
    let count = write_media(&mut out, media()).unwrap();
    assert_eq!(count, 1);
    assert_eq!(
      out.position(),
      HEADER_EXAMPLE.len() as u64,
      "writer left at the end"
    );
    assert_eq!(out.into_inner(), HEADER_EXAMPLE);
  }

  #[test]
  fn write_media_without_entries_is_header_only() {
    let mut out = Cursor::new(Vec::new());
    let count = write_media(&mut out, Vec::<(String, Vec<u8>)>::new()).unwrap();
    assert_eq!(count, 0);
    let expected: &[&[u8]] = &[
      b"TAURIMED",
      &1u32.to_le_bytes(),  // version
      &0u32.to_le_bytes(),  // count
      &32u64.to_le_bytes(), // index_offset, right after the header
      &0u64.to_le_bytes(),  // index_len
    ];
    assert_eq!(out.into_inner(), expected.concat());
  }

  #[test]
  fn write_media_accumulates_offsets() {
    let mut out = Cursor::new(Vec::new());
    let media = [
      ("/a.mp3".to_string(), b"abc".as_slice()),
      ("/b.ogg".to_string(), b"de".as_slice()),
    ];
    let count = write_media(&mut out, media).unwrap();
    assert_eq!(count, 2);
    let expected: &[&[u8]] = &[
      b"TAURIMED",
      &1u32.to_le_bytes(),
      &2u32.to_le_bytes(),
      &37u64.to_le_bytes(), // index_offset: 32 + 3 + 2
      &52u64.to_le_bytes(), // index_len: 2 * (8 + 8 + 4) + 6 + 6
      b"abc",
      b"de",
      &32u64.to_le_bytes(), // /a.mp3 data_offset
      &3u64.to_le_bytes(),
      &6u32.to_le_bytes(),
      b"/a.mp3",
      &35u64.to_le_bytes(), // /b.ogg data_offset: 32 + 3
      &2u64.to_le_bytes(),
      &6u32.to_le_bytes(),
      b"/b.ogg",
    ];
    assert_eq!(out.into_inner(), expected.concat());
  }

  #[test]
  fn is_media_key_matches_media_extensions() {
    for key in [
      "/test.mp4",
      "/A.MP4",
      "/x.webm",
      "/media/clip.mkv",
      "/vidéos/mon clip.flac",
    ] {
      assert!(is_media_key(key), "{key} should be media");
    }
    for key in [
      "/index.html",
      "/app.ts",
      "/mp4",
      "/clip.mp4/index.js",
      "/archive.mp4.gz",
    ] {
      assert!(!is_media_key(key), "{key} should not be media");
    }
  }

  #[test]
  fn sealed_memfd_holds_golden_and_is_read_only() {
    let (fd, count) = sealed_memfd(|file| write_media(file, media())).unwrap();
    assert_eq!(count, 1);

    let seals = fcntl_get_seals(&fd).unwrap();
    let required = SealFlags::SHRINK | SealFlags::GROW | SealFlags::WRITE | SealFlags::SEAL;
    assert!(seals.contains(required), "missing seals, got {seals:?}");

    let file = File::from(fd);
    assert_eq!(file.metadata().unwrap().len(), HEADER_EXAMPLE.len() as u64);
    let mut content = vec![0; HEADER_EXAMPLE.len()];
    file.read_exact_at(&mut content, 0).unwrap();
    assert_eq!(content, HEADER_EXAMPLE);

    assert!(file.write_at(b"x", 0).is_err(), "WRITE seal");
    assert!(file.set_len(0).is_err(), "SHRINK seal");
    assert!(
      file.set_len(HEADER_EXAMPLE.len() as u64 + 1).is_err(),
      "GROW seal"
    );
  }

  #[test]
  fn sealed_memfd_propagates_fill_error() {
    let result = sealed_memfd(|_| Err(io::Error::other("fill failed")));
    assert_eq!(result.unwrap_err().to_string(), "fill failed");
  }
}

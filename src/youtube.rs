//! Songs from YouTube through yt-dlp. Audio and a video-only stream are
//! saved to the cache folder, so a song needs the internet only once.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Hit {
    pub id: String,
    pub title: String,
    #[serde(default)]
    pub channel: Option<String>,
    #[serde(default)]
    pub duration: Option<f64>,
}

impl Hit {
    pub fn url(&self) -> String {
        format!("https://www.youtube.com/watch?v={}", self.id)
    }
}

/// A song in the cache: audio, and the karaoke video if it was fetched.
#[derive(Debug, Clone)]
pub struct Cached {
    pub hit: Hit,
    pub audio: PathBuf,
    pub video: Option<PathBuf>,
}

fn yt_dlp() -> Command {
    let mut c = Command::new("yt-dlp");
    c.args(["--no-warnings", "--no-progress", "--no-playlist"]);
    c.stdin(Stdio::null());
    c
}

fn run(mut cmd: Command) -> Result<String> {
    let out = cmd
        .output()
        .context("running yt-dlp (install it with `brew install yt-dlp`)")?;
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr);
        bail!(
            "yt-dlp failed: {}",
            err.lines().last().unwrap_or("unknown error")
        );
    }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

pub fn is_url(text: &str) -> bool {
    text.contains("youtube.com/") || text.contains("youtu.be/")
}

/// Searches YouTube. Adds "karaoke" to the query unless it is already
/// there, since karaoke uploads carry the lyrics on screen. A YouTube link
/// returns just that video.
pub fn search(query: &str) -> Result<Vec<Hit>> {
    let mut cmd = yt_dlp();
    cmd.arg("--dump-json");
    if is_url(query) {
        cmd.arg(query.trim());
    } else {
        let q = if query.to_lowercase().contains("karaoke") {
            query.to_string()
        } else {
            format!("{query} karaoke")
        };
        cmd.args(["--flat-playlist", &format!("ytsearch12:{q}")]);
    }
    let text = run(cmd)?;
    Ok(text
        .lines()
        .filter_map(|l| serde_json::from_str::<Hit>(l).ok())
        .collect())
}

fn find_with_prefix(dir: &Path, prefix: &str) -> Option<PathBuf> {
    fs::read_dir(dir)
        .ok()?
        .flatten()
        .map(|e| e.path())
        .find(|p| {
            p.file_name().and_then(|n| n.to_str()).is_some_and(|n| {
                n.starts_with(prefix) && !n.ends_with(".part") && !n.ends_with(".json")
            })
        })
}

/// Downloads the audio (M4A when offered, which symphonia reads directly)
/// and a video-only stream up to 720p. Already cached files are reused.
pub fn download(hit: &Hit, dir: &Path) -> Result<Cached> {
    fs::create_dir_all(dir)?;
    fs::write(
        dir.join(format!("{}.json", hit.id)),
        serde_json::to_string(hit)?,
    )?;
    let audio_prefix = format!("{}.audio.", hit.id);
    let video_prefix = format!("{}.video.", hit.id);

    let audio = match find_with_prefix(dir, &audio_prefix) {
        Some(p) => p,
        None => {
            let mut cmd = yt_dlp();
            cmd.args(["-f", "bestaudio[ext=m4a]/bestaudio", "-o"])
                .arg(dir.join(format!("{audio_prefix}%(ext)s")))
                .arg(hit.url());
            run(cmd)?;
            find_with_prefix(dir, &audio_prefix).context("yt-dlp saved no audio")?
        }
    };
    let video = match find_with_prefix(dir, &video_prefix) {
        Some(p) => Some(p),
        None => {
            let mut cmd = yt_dlp();
            cmd.args([
                "-f",
                // H.264 first: Macs decode it in hardware, so playback stays
                // smooth. AV1 and VP9 often fall back to the CPU and stutter.
                "bv*[vcodec^=avc1][height<=720][fps<=30]/bv*[vcodec^=avc1][height<=720]/bv*[height<=720]/b[height<=720]",
                "-o",
            ])
            .arg(dir.join(format!("{video_prefix}%(ext)s")))
            .arg(hit.url());
            // The song still works without its video.
            run(cmd)
                .ok()
                .and_then(|_| find_with_prefix(dir, &video_prefix))
        }
    };
    Ok(Cached {
        hit: hit.clone(),
        audio,
        video,
    })
}

/// Lists songs already in the cache, newest first.
pub fn library(dir: &Path) -> Vec<Cached> {
    let Ok(entries) = fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut songs: Vec<(std::time::SystemTime, Cached)> = entries
        .flatten()
        .filter(|e| e.path().extension().is_some_and(|x| x == "json"))
        .filter_map(|e| {
            let hit: Hit = serde_json::from_str(&fs::read_to_string(e.path()).ok()?).ok()?;
            let audio = find_with_prefix(dir, &format!("{}.audio.", hit.id))?;
            let video = find_with_prefix(dir, &format!("{}.video.", hit.id));
            let time = e.metadata().and_then(|m| m.modified()).ok()?;
            Some((time, Cached { hit, audio, video }))
        })
        .collect();
    songs.sort_by_key(|s| std::cmp::Reverse(s.0));
    songs.into_iter().map(|(_, c)| c).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn library_lists_complete_downloads_only() {
        let dir = std::env::temp_dir().join(format!("karaoke-lib-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let hit = |id: &str| Hit {
            id: id.into(),
            title: format!("Song {id}"),
            channel: None,
            duration: Some(200.0),
        };
        for id in ["aaa", "bbb"] {
            fs::write(
                dir.join(format!("{id}.json")),
                serde_json::to_string(&hit(id)).unwrap(),
            )
            .unwrap();
        }
        fs::write(dir.join("aaa.audio.m4a"), b"x").unwrap();
        fs::write(dir.join("aaa.video.mp4"), b"x").unwrap();
        fs::write(dir.join("bbb.audio.webm.part"), b"x").unwrap();
        let lib = library(&dir);
        assert_eq!(lib.len(), 1);
        assert_eq!(lib[0].hit.title, "Song aaa");
        assert!(lib[0].video.is_some());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn parses_search_output() {
        let line = r#"{"id":"dQw4w9WgXcQ","title":"Some Song (Karaoke Version)","channel":"Sing King","duration":213.0,"extra":1}"#;
        let hit: Hit = serde_json::from_str(line).unwrap();
        assert_eq!(hit.url(), "https://www.youtube.com/watch?v=dQw4w9WgXcQ");
        assert_eq!(hit.duration, Some(213.0));
    }
}

//! A movie's clips as one film: the last frame of a clip (a take carrying on starts from
//! it) and the clips joined into one mp4.
//!
//! Joining copies the clips' H.264 and AAC as they are (no re-encode: lossless and quick).
//! Every clip comes from the same generator at the same size, so they share one set of
//! encoder parameters. Where a take carries on, its next clip starts from the exact last
//! frame of the one before: that frame would show twice, so the earlier clip's last frame
//! is dropped (nothing refers to a clip's final frame, so it drops cleanly).
//!
//! Everything stays in memory (nothing decrypted ever touches disk).

use std::io::Cursor;

use mp4::{
    AacConfig, AvcConfig, MediaConfig, Mp4Config, Mp4Reader, Mp4Sample, Mp4Writer, TrackConfig,
    TrackType,
};

/// One clip of the film.
pub struct ClipIn<'a> {
    pub mp4: &'a [u8],
    /// The next clip carries this one's take on (drop this one's last frame).
    pub carried_on: bool,
}

struct Track {
    id: u32,
    timescale: u32,
    samples: Vec<Mp4Sample>,
}

struct Clip {
    width: u16,
    height: u16,
    sps: Vec<u8>,
    pps: Vec<u8>,
    video: Track,
    audio: Option<(AacConfig, Track)>,
}

fn read(mp4: &[u8]) -> Result<Clip, String> {
    let mut r = Mp4Reader::read_header(Cursor::new(mp4), mp4.len() as u64)
        .map_err(|e| format!("not an mp4: {e}"))?;
    let mut video = None;
    let mut audio = None;
    for (id, t) in r.tracks() {
        match t.track_type() {
            Ok(TrackType::Video) if video.is_none() => {
                video = Some((
                    *id,
                    t.timescale(),
                    t.width(),
                    t.height(),
                    t.sequence_parameter_set()
                        .map_err(|e| format!("not H.264: {e}"))?
                        .to_vec(),
                    t.picture_parameter_set()
                        .map_err(|e| format!("not H.264: {e}"))?
                        .to_vec(),
                ));
            }
            Ok(TrackType::Audio) if audio.is_none() => {
                let conf = AacConfig {
                    bitrate: t.bitrate(),
                    profile: t.audio_profile().map_err(|e| format!("audio: {e}"))?,
                    freq_index: t.sample_freq_index().map_err(|e| format!("audio: {e}"))?,
                    chan_conf: t.channel_config().map_err(|e| format!("audio: {e}"))?,
                };
                audio = Some((*id, t.timescale(), conf));
            }
            _ => {}
        }
    }
    let (vid, vscale, width, height, sps, pps) = video.ok_or("no video in a clip")?;
    let mut samples = |id: u32| -> Result<Vec<Mp4Sample>, String> {
        let n = r.sample_count(id).map_err(|e| e.to_string())?;
        let mut out = Vec::with_capacity(n as usize);
        for i in 1..=n {
            if let Some(s) = r.read_sample(id, i).map_err(|e| e.to_string())? {
                out.push(s);
            }
        }
        Ok(out)
    };
    let video = Track {
        id: vid,
        timescale: vscale,
        samples: samples(vid)?,
    };
    let audio = match audio {
        Some((id, timescale, conf)) => Some((
            conf,
            Track {
                id,
                timescale,
                samples: samples(id)?,
            },
        )),
        None => None,
    };
    let _ = (video.id, audio.as_ref().map(|a| a.1.id));
    Ok(Clip {
        width,
        height,
        sps,
        pps,
        video,
        audio,
    })
}

/// Join clips into one mp4 (see the module docs).
pub fn join(clips: &[ClipIn]) -> Result<Vec<u8>, String> {
    let parsed: Vec<Clip> = clips
        .iter()
        .map(|c| read(c.mp4))
        .collect::<Result<_, _>>()?;
    let first = parsed.first().ok_or("no clips")?;
    for (i, c) in parsed.iter().enumerate() {
        if (c.width, c.height) != (first.width, first.height) {
            return Err(format!(
                "clip {} is {}x{}, the film {}x{}",
                i + 1,
                c.width,
                c.height,
                first.width,
                first.height
            ));
        }
        if c.sps != first.sps || c.pps != first.pps {
            return Err(format!(
                "clip {} was encoded differently from the first (make it again to join it)",
                i + 1
            ));
        }
    }
    let vscale = first.video.timescale;
    let audio_conf = parsed
        .iter()
        .find_map(|c| c.audio.as_ref().map(|a| a.0.clone()));
    let ascale = parsed
        .iter()
        .find_map(|c| c.audio.as_ref().map(|a| a.1.timescale))
        .unwrap_or(1);
    let config = Mp4Config {
        major_brand: str::parse("isom").expect("fourcc"),
        minor_version: 512,
        compatible_brands: ["isom", "iso2", "avc1", "mp41"]
            .iter()
            .map(|b| str::parse(b).expect("fourcc"))
            .collect(),
        timescale: 1000,
    };
    let mut w = Mp4Writer::write_start(Cursor::new(Vec::new()), &config)
        .map_err(|e| format!("mp4 writer: {e}"))?;
    w.add_track(&TrackConfig {
        track_type: TrackType::Video,
        timescale: vscale,
        language: "und".into(),
        media_conf: MediaConfig::AvcConfig(AvcConfig {
            width: first.width,
            height: first.height,
            seq_param_set: first.sps.clone(),
            pic_param_set: first.pps.clone(),
        }),
    })
    .map_err(|e| format!("mp4 video track: {e}"))?;
    if let Some(conf) = &audio_conf {
        w.add_track(&TrackConfig {
            track_type: TrackType::Audio,
            timescale: ascale,
            language: "und".into(),
            media_conf: MediaConfig::AacConfig(conf.clone()),
        })
        .map_err(|e| format!("mp4 audio track: {e}"))?;
    }
    // Where each track is (in its own timescale), and the film's time so far (seconds):
    // each clip's sound is fitted to its pictures, so sound and picture never drift.
    let (mut vt, mut at) = (0u64, 0u64);
    for (c, clip) in parsed.iter().zip(clips) {
        let rescale = |d: u32| (d as u64 * vscale as u64 / c.video.timescale.max(1) as u64) as u32;
        let keep = if clip.carried_on {
            c.video.samples.len().saturating_sub(1)
        } else {
            c.video.samples.len()
        };
        for s in c.video.samples.iter().take(keep) {
            let d = rescale(s.duration);
            w.write_sample(
                1,
                &Mp4Sample {
                    start_time: vt,
                    duration: d,
                    rendering_offset: s.rendering_offset,
                    is_sync: s.is_sync,
                    bytes: s.bytes.clone(),
                },
            )
            .map_err(|e| format!("mp4 write: {e}"))?;
            vt += d as u64;
        }
        if audio_conf.is_none() {
            continue;
        }
        // The sound up to where the pictures now end (whole packets: within one of it).
        let until = vt * ascale as u64 / vscale.max(1) as u64;
        let packets: Vec<&Mp4Sample> = c
            .audio
            .as_ref()
            .map(|a| a.1.samples.iter().collect())
            .unwrap_or_default();
        let mut i = 0;
        while at < until {
            match packets.get(i) {
                Some(p) => {
                    let d = p.duration.max(1);
                    // Stop short rather than overshoot by more than half a packet.
                    if at + (d as u64) / 2 > until {
                        break;
                    }
                    w.write_sample(
                        2,
                        &Mp4Sample {
                            start_time: at,
                            duration: d,
                            rendering_offset: 0,
                            is_sync: true,
                            bytes: p.bytes.clone(),
                        },
                    )
                    .map_err(|e| format!("mp4 write: {e}"))?;
                    at += d as u64;
                    i += 1;
                }
                // A clip with less sound than picture (or none): silence is a gap.
                None => break,
            }
        }
        if at < until {
            // Skip ahead: the next clip's sound starts with its pictures.
            at = until;
        }
    }
    w.write_end().map_err(|e| format!("mp4 end: {e}"))?;
    Ok(w.into_writer().into_inner())
}

/// The last frame of an mp4 clip, as a PNG.
pub fn last_frame_png(mp4: &[u8]) -> Result<Vec<u8>, String> {
    use openh264::decoder::Decoder;
    use openh264::formats::YUVSource;
    let c = read(mp4)?;
    let length = 4; // avcC NAL length size (openh264 and thinfer write 4).
    let start = [0u8, 0, 0, 1];
    let mut dec = Decoder::new().map_err(|e| format!("h264 decoder: {e}"))?;
    let mut au = Vec::new();
    let mut last: Option<(Vec<u8>, usize, usize)> = None;
    let n = c.video.samples.len();
    for (i, s) in c.video.samples.iter().enumerate() {
        au.clear();
        if i == 0 {
            au.extend_from_slice(&start);
            au.extend_from_slice(&c.sps);
            au.extend_from_slice(&start);
            au.extend_from_slice(&c.pps);
        }
        let mut b = &s.bytes[..];
        while b.len() >= length {
            let len = u32::from_be_bytes([b[0], b[1], b[2], b[3]]) as usize;
            b = &b[length..];
            let take = len.min(b.len());
            au.extend_from_slice(&start);
            au.extend_from_slice(&b[..take]);
            b = &b[take..];
        }
        // Only the last frame is turned into pixels (each decode still has to run).
        match dec.decode(&au) {
            Ok(Some(yuv)) if i + 1 == n => {
                let (w, h) = yuv.dimensions();
                let mut rgb = vec![0u8; w * h * 3];
                yuv.write_rgb8(&mut rgb);
                last = Some((rgb, w, h));
            }
            Ok(_) => {}
            // A damaged frame mid-clip: carry on to the last one.
            Err(_) if i + 1 < n => {}
            Err(e) => return Err(format!("h264 decode: {e}")),
        }
    }
    // Frames the decoder still holds (a stream that reorders) come after any it gave
    // back: the last of them is the clip's last frame.
    if let Ok(rest) = dec.flush_remaining()
        && let Some(yuv) = rest.last()
    {
        let (w, h) = yuv.dimensions();
        let mut rgb = vec![0u8; w * h * 3];
        yuv.write_rgb8(&mut rgb);
        last = Some((rgb, w, h));
    }
    let (rgb, w, h) = last.ok_or("no frame decoded")?;
    let mut out = Vec::new();
    {
        let mut enc = png::Encoder::new(&mut out, w as u32, h as u32);
        enc.set_color(png::ColorType::Rgb);
        enc.set_depth(png::BitDepth::Eight);
        let mut wr = enc.write_header().map_err(|e| format!("png: {e}"))?;
        wr.write_image_data(&rgb).map_err(|e| format!("png: {e}"))?;
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn clip(frames: usize, shade: u8) -> Vec<u8> {
        yarner_testkit::video::mp4(frames, 64, 48, 24, shade)
    }

    fn frames(mp4: &[u8]) -> u32 {
        let r = Mp4Reader::read_header(Cursor::new(mp4), mp4.len() as u64).unwrap();
        let (id, _) = r
            .tracks()
            .iter()
            .find(|(_, t)| matches!(t.track_type(), Ok(TrackType::Video)))
            .unwrap();
        r.sample_count(*id).unwrap()
    }

    #[test]
    fn clips_join_and_a_carried_on_take_drops_its_seam_frame() {
        let (a, b, c) = (clip(5, 40), clip(4, 120), clip(3, 200));
        let film = join(&[
            ClipIn {
                mp4: &a,
                carried_on: true,
            },
            ClipIn {
                mp4: &b,
                carried_on: false,
            },
            ClipIn {
                mp4: &c,
                carried_on: false,
            },
        ])
        .unwrap();
        assert_eq!(frames(&film), 4 + 4 + 3);
        // It plays: the last frame is the last clip's.
        let png = last_frame_png(&film).unwrap();
        let img = png::Decoder::new(Cursor::new(png)).read_info();
        let mut img = img.unwrap();
        let mut buf = vec![0; img.output_buffer_size()];
        img.next_frame(&mut buf).unwrap();
        let mid = buf[buf.len() / 2] as i32;
        assert!((mid - 200).abs() < 12, "last frame shade {mid}");
    }

    #[test]
    fn a_clips_last_frame_comes_out_as_a_picture() {
        let png = last_frame_png(&clip(6, 90)).unwrap();
        assert!(png.starts_with(&[0x89, b'P', b'N', b'G']));
    }
}

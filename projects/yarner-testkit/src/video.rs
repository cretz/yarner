//! Tiny real videos for the mock: flat-colored H.264 in an mp4 (no sound), so players,
//! last frames and the film join work against mock output.

use std::io::Cursor;

use mp4::{AvcConfig, MediaConfig, Mp4Config, Mp4Sample, Mp4Writer, TrackConfig, TrackType};

/// `frames` frames of one flat `shade` at `w`x`h` (even), `fps` a second.
pub fn mp4(frames: usize, w: usize, h: usize, fps: u32, shade: u8) -> Vec<u8> {
    use openh264::encoder::Encoder;
    use openh264::formats::{RgbSliceU8, YUVBuffer};
    let mut enc = Encoder::new().expect("h264 encoder");
    let rgb = vec![shade; w * h * 3];
    let mut samples = vec![];
    let (mut sps, mut pps) = (vec![], vec![]);
    for _ in 0..frames.max(1) {
        let yuv = YUVBuffer::from_rgb_source(RgbSliceU8::new(&rgb, (w, h)));
        let bs = enc.encode(&yuv).expect("h264 encode");
        let mut avcc = vec![];
        let mut sync = false;
        for l in 0..bs.num_layers() {
            let layer = bs.layer(l).expect("layer");
            for n in 0..layer.nal_count() {
                let nal = layer.nal_unit(n).expect("nal");
                let body = nal
                    .strip_prefix(&[0, 0, 0, 1][..])
                    .or_else(|| nal.strip_prefix(&[0, 0, 1][..]))
                    .unwrap_or(nal);
                match body[0] & 0x1f {
                    7 => sps = body.to_vec(),
                    8 => pps = body.to_vec(),
                    t => {
                        sync |= t == 5;
                        avcc.extend_from_slice(&(body.len() as u32).to_be_bytes());
                        avcc.extend_from_slice(body);
                    }
                }
            }
        }
        samples.push((sync, avcc));
    }
    let config = Mp4Config {
        major_brand: str::parse("isom").expect("fourcc"),
        minor_version: 512,
        compatible_brands: vec![str::parse("isom").expect("fourcc")],
        timescale: 1000,
    };
    let mut wr = Mp4Writer::write_start(Cursor::new(Vec::new()), &config).expect("mp4");
    wr.add_track(&TrackConfig {
        track_type: TrackType::Video,
        timescale: fps,
        language: "und".into(),
        media_conf: MediaConfig::AvcConfig(AvcConfig {
            width: w as u16,
            height: h as u16,
            seq_param_set: sps,
            pic_param_set: pps,
        }),
    })
    .expect("mp4 track");
    for (i, (sync, b)) in samples.into_iter().enumerate() {
        wr.write_sample(
            1,
            &Mp4Sample {
                start_time: i as u64,
                duration: 1,
                rendering_offset: 0,
                is_sync: sync,
                bytes: b.into(),
            },
        )
        .expect("mp4 sample");
    }
    wr.write_end().expect("mp4 end");
    wr.into_writer().into_inner()
}

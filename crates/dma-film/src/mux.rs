//! Implements 13:15:6i: a voiced run's sound put into its fragmented MP4 beside the video, by the worker itself so
//! every run of a date gets the same init and its packets land exactly where the date's timeline puts them. The
//! init gains a sound track (track 2: AAC-LC, mono, 48 kHz, fixed bytes, no edit list) and its `trex`; each
//! fragment gains a second `traf` (`tfhd` default-base-is-moof with 1,024-sample durations, `tfdt` its first
//! packet's sample, `trun` with each packet's size) and the packets after the video's in its `mdat`, the video's
//! `trun` data offset moved on to match. The fragments' `sidx` boxes, which would no longer add up, are left out.

use crate::runs::{MpBox, boxes, child};
use crate::sound::{PACKET, SR, packet_at};
use anyhow::{Result, anyhow, bail};

/// The sound's track.
pub const TRACK: u32 = 2;

fn bx(kind: &[u8; 4], body: &[u8]) -> Vec<u8> {
    let mut b = Vec::with_capacity(8 + body.len());
    b.extend_from_slice(&((8 + body.len()) as u32).to_be_bytes());
    b.extend_from_slice(kind);
    b.extend_from_slice(body);
    b
}

fn full(kind: &[u8; 4], version: u8, flags: u32, body: &[u8]) -> Vec<u8> {
    let mut v = vec![version];
    v.extend_from_slice(&flags.to_be_bytes()[1..]);
    v.extend_from_slice(body);
    bx(kind, &v)
}

fn be32(v: u32) -> [u8; 4] {
    v.to_be_bytes()
}

/// The sound track's `trak`: the same bytes for every run of every date.
fn sound_trak() -> Vec<u8> {
    let mut tkhd = vec![];
    for v in [0u32, 0, TRACK, 0, 0, 0, 0] {
        tkhd.extend_from_slice(&be32(v)); // created, modified, track, reserved, duration, reserved x2
    }
    tkhd.extend_from_slice(&[0, 0, 0, 1, 1, 0, 0, 0]); // layer, alternate group 1, volume 1.0, reserved
    for v in [0x0001_0000u32, 0, 0, 0, 0x0001_0000, 0, 0, 0, 0x4000_0000] {
        tkhd.extend_from_slice(&be32(v));
    }
    tkhd.extend_from_slice(&[0; 8]); // width, height
    let mut mdhd = vec![];
    for v in [0u32, 0, SR, 0] {
        mdhd.extend_from_slice(&be32(v));
    }
    mdhd.extend_from_slice(&[0x55, 0xC4, 0, 0]); // "und"
    let mut hdlr = vec![0; 4];
    hdlr.extend_from_slice(b"soun");
    hdlr.extend_from_slice(&[0; 12]);
    hdlr.extend_from_slice(b"SoundHandler\0");
    let dinf = bx(
        b"dinf",
        &full(
            b"dref",
            0,
            0,
            &[&be32(1)[..], &full(b"url ", 0, 1, &[])].concat(),
        ),
    );
    // esds: ES_Descriptor > DecoderConfigDescriptor (AAC, audio, 128 kb/s) > AudioSpecificConfig (LC, 48 kHz,
    // mono: 0x11 0x88), and the SLConfigDescriptor
    let dsi = [0x05, 2, 0x11, 0x88];
    let mut dcd = vec![0x40, 0x15, 0, 0, 0];
    dcd.extend_from_slice(&be32(128_000));
    dcd.extend_from_slice(&be32(128_000));
    dcd.extend_from_slice(&dsi);
    let mut es = vec![0, 0, 0, 0x04, dcd.len() as u8];
    es.extend_from_slice(&dcd);
    es.extend_from_slice(&[0x06, 1, 0x02]);
    let mut esd = vec![0x03, es.len() as u8];
    esd.extend_from_slice(&es);
    let mut mp4a = vec![0; 6];
    mp4a.extend_from_slice(&[0, 1]); // data reference
    mp4a.extend_from_slice(&[0; 8]);
    mp4a.extend_from_slice(&[0, 1, 0, 16, 0, 0, 0, 0]); // mono, 16 bits
    mp4a.extend_from_slice(&be32(SR << 16));
    mp4a.extend_from_slice(&full(b"esds", 0, 0, &esd));
    let stbl = bx(
        b"stbl",
        &[
            full(b"stsd", 0, 0, &[&be32(1)[..], &bx(b"mp4a", &mp4a)].concat()),
            full(b"stts", 0, 0, &be32(0)),
            full(b"stsc", 0, 0, &be32(0)),
            full(b"stsz", 0, 0, &[0; 8]),
            full(b"stco", 0, 0, &be32(0)),
        ]
        .concat(),
    );
    let minf = bx(
        b"minf",
        &[full(b"smhd", 0, 0, &[0; 4]), dinf, stbl].concat(),
    );
    let mdia = bx(
        b"mdia",
        &[full(b"mdhd", 0, 0, &mdhd), full(b"hdlr", 0, 0, &hdlr), minf].concat(),
    );
    bx(b"trak", &[full(b"tkhd", 0, 3, &tkhd), mdia].concat())
}

fn sound_trex() -> Vec<u8> {
    let mut b = vec![];
    for v in [TRACK, 1, PACKET as u32, 0, 0x0200_0000] {
        b.extend_from_slice(&be32(v));
    }
    full(b"trex", 0, 0, &b)
}

/// A video-only `init.mp4` with the sound track added (13:15:6i).
pub fn init_with_sound(init: &[u8]) -> Result<Vec<u8>> {
    let n = init.len();
    let mut out = vec![];
    for (kind, start, body, end) in boxes(init, 0, n)? {
        if &kind != b"moov" {
            out.extend_from_slice(&init[start..end]);
            continue;
        }
        let mut moov = vec![];
        let mut traks = 0;
        for (k, s, b, e) in boxes(init, body, end)? {
            match &k {
                b"mvhd" => {
                    let mut m = init[s..e].to_vec();
                    let at = m.len() - 4; // next_track_ID ends the box
                    m[at..].copy_from_slice(&be32(TRACK + 1));
                    moov.extend_from_slice(&m);
                }
                b"trak" => {
                    traks += 1;
                    moov.extend_from_slice(&init[s..e]);
                    moov.extend_from_slice(&sound_trak());
                }
                b"mvex" => {
                    let mut kids = init[b..e].to_vec();
                    kids.extend_from_slice(&sound_trex());
                    moov.extend_from_slice(&bx(b"mvex", &kids));
                }
                _ => moov.extend_from_slice(&init[s..e]),
            }
        }
        if traks != 1 {
            bail!("the init has {traks} tracks, not one");
        }
        out.extend_from_slice(&bx(b"moov", &moov));
    }
    Ok(out)
}

/// The video `trun`'s sample count and the place of its data offset, checking the `tfhd` counts from the `moof`.
fn video_trun(b: &[u8], traf: &MpBox) -> Result<(u32, usize)> {
    let (ts, te) =
        child(b, traf.2, traf.3, b"tfhd")?.ok_or_else(|| anyhow!("a traf without tfhd"))?;
    let flags = u32::from_be_bytes([0, b[ts + 1], b[ts + 2], b[ts + 3]]);
    if ts + 8 > te || flags & 1 != 0 || flags & 0x02_0000 == 0 {
        bail!("the video's fragments are not based on their moof (tfhd flags {flags:06x})");
    }
    let (rs, _) =
        child(b, traf.2, traf.3, b"trun")?.ok_or_else(|| anyhow!("a traf without trun"))?;
    let flags = u32::from_be_bytes([0, b[rs + 1], b[rs + 2], b[rs + 3]]);
    if flags & 1 == 0 {
        bail!("the video's trun has no data offset");
    }
    let count = u32::from_be_bytes(b[rs + 4..rs + 8].try_into()?);
    Ok((count, rs + 8))
}

/// The sound's `traf` for packets of these sizes from packet `first`, its data `offset` from the `moof`.
fn sound_traf(first: u64, sizes: &[usize], offset: u32) -> Vec<u8> {
    let mut tfhd = be32(TRACK).to_vec();
    tfhd.extend_from_slice(&be32(PACKET as u32));
    tfhd.extend_from_slice(&be32(0x0200_0000));
    let mut trun = be32(sizes.len() as u32).to_vec();
    trun.extend_from_slice(&be32(offset));
    for s in sizes {
        trun.extend_from_slice(&be32(*s as u32));
    }
    bx(
        b"traf",
        &[
            full(b"tfhd", 0, 0x02_0000 | 0x08 | 0x20, &tfhd),
            full(b"tfdt", 1, 0, &(first * PACKET).to_be_bytes()),
            full(b"trun", 0, 0x01 | 0x200, &trun),
        ]
        .concat(),
    )
}

/// 13:15:6i: a run's fragments (video only, as `runs::draw` leaves them, starting at video frame `first`) with
/// packets `packet_at(first)..` of the date's sound: each fragment those that start within its frames, the last
/// all that are left.
pub fn add_sound(body: &[u8], first: u64, packets: &[Vec<u8>]) -> Result<Vec<u8>> {
    let n = body.len();
    let all = boxes(body, 0, n)?;
    let moofs = all.iter().filter(|x| &x.0 == b"moof").count();
    let p0 = packet_at(first);
    let (mut frame, mut used, mut seen) = (first, 0usize, 0usize);
    let mut out = Vec::with_capacity(n + packets.iter().map(Vec::len).sum::<usize>() + moofs * 64);
    let mut i = 0;
    while i < all.len() {
        let (kind, s, b, e) = all[i];
        match &kind {
            b"sidx" => {}
            b"moof" => {
                let Some(&(mk, _, mb, me)) = all.get(i + 1) else {
                    bail!("a moof without its mdat")
                };
                if &mk != b"mdat" {
                    bail!("a moof not followed by its mdat");
                }
                seen += 1;
                let kids = boxes(body, b, e)?;
                let traf = kids
                    .iter()
                    .find(|x| &x.0 == b"traf")
                    .ok_or_else(|| anyhow!("a moof without traf"))?;
                if kids.iter().filter(|x| &x.0 == b"traf").count() != 1 {
                    bail!("a fragment that already has two tracks");
                }
                let (count, off_at) = video_trun(body, traf)?;
                frame += count as u64;
                let take = if seen == moofs {
                    packets.len() - used
                } else {
                    (packet_at(frame) - p0) as usize - used
                };
                let take = take.min(packets.len() - used);
                let mine = &packets[used..used + take];
                let old_off = i32::from_be_bytes(body[off_at..off_at + 4].try_into()?) as i64;
                let rel = old_off - (e - s) as i64 - (mb - all[i + 1].1) as i64;
                if rel < 0 {
                    bail!("the video's data is not in its mdat");
                }
                let video = &body[mb..me];
                let sizes: Vec<usize> = mine.iter().map(Vec::len).collect();
                // the new moof: mfhd, the video's traf (offset moved on), the sound's traf
                let atraf_len = if mine.is_empty() {
                    0
                } else {
                    sound_traf(0, &sizes, 0).len()
                };
                let moof_len = (e - s) + atraf_len;
                let mut moof = vec![];
                for (k, ks, _, ke) in &kids {
                    let mut x = body[*ks..*ke].to_vec();
                    if k == b"traf" {
                        let at = off_at - ks;
                        let v = (moof_len as i64 + 8 + rel) as i32;
                        x[at..at + 4].copy_from_slice(&v.to_be_bytes());
                    }
                    moof.extend_from_slice(&x);
                }
                if !mine.is_empty() {
                    let off = (moof_len + 8 + video.len()) as u32;
                    moof.extend_from_slice(&sound_traf(p0 + used as u64, &sizes, off));
                }
                let moof = bx(b"moof", &moof);
                debug_assert_eq!(moof.len(), moof_len);
                out.extend_from_slice(&moof);
                let mut mdat = video.to_vec();
                for p in mine {
                    mdat.extend_from_slice(p);
                }
                out.extend_from_slice(&bx(b"mdat", &mdat));
                used += take;
                i += 2;
                continue;
            }
            _ => out.extend_from_slice(&body[s..e]),
        }
        i += 1;
    }
    if used != packets.len() {
        bail!("{} of {} sound packets placed", used, packets.len());
    }
    Ok(out)
}

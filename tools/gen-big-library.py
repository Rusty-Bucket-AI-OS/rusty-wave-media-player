#!/usr/bin/env python3
"""Generate a big, tagged, synthetic music library for measuring library scans (see docs/reference/development.md).

    tools/gen-big-library.py <outdir> [tracks]

Writes <outdir>/Artist NNN/Album NNNN/NN Title.(mp3|flac): 10,000 tracks by default, ten to an album. The audio is a few rendered tones,
the same in many files; the tags are written here, so it takes seconds, not an ffmpeg run per track. Three albums in four are MP3, one is
FLAC. Every album has its own 1000 x 1000 JPEG cover: embedded in every track of nine albums in ten, a cover.jpg in the tenth. Everything
comes from SEED: two runs write the same library.
"""
import os
import random
import struct
import subprocess
import sys

SEED = 20261216
PER_ALBUM = 10
ALBUMS_PER_ARTIST = 4
WORDS = ("Glass Ember Static Harbor Lantern Velvet Orbit Pulse Mirage Echo Drift Neon Meadow Circuit Whisper Tidal Prism Cinder "
         "Aurora Signal Hollow Rain Violet Wire Café Señor Über Déjà").split()
GENRES = ["Ambient", "Rock", "Folk", "Electronic", "Jazz", "Classical"]


def ffmpeg(*args):
    subprocess.run(["ffmpeg", "-v", "error", "-y", *args], check=True)


def tones(tmp, ext, codec, count=6):
    """`count` rendered tones of 20 s, as bytes."""
    out = []
    for i in range(count):
        path = os.path.join(tmp, f"tone{i}.{ext}")
        ffmpeg("-f", "lavfi", "-i", f"sine=frequency={220 + 60 * i}:sample_rate=44100:duration=20", "-ac", "2",
               *codec, "-map_metadata", "-1", path)
        with open(path, "rb") as f:
            out.append(f.read())
    return out


def strip_id3(data):
    if data[:3] != b"ID3":
        return data
    n = 0
    for b in data[6:10]:
        n = n << 7 | b
    return data[10 + n:]


def synchsafe(n):
    return bytes((n >> s) & 0x7F for s in (21, 14, 7, 0))


def id3(tags, cover):
    frames = b""
    for key, value in tags.items():
        body = b"\x03" + value.encode()
        frames += key.encode() + synchsafe(len(body)) + b"\0\0" + body
    if cover:
        body = b"\x03image/jpeg\0\x03\0" + cover
        frames += b"APIC" + synchsafe(len(body)) + b"\0\0" + body
    return b"ID3\x04\0\0" + synchsafe(len(frames)) + frames


def flac(stream, tags, cover):
    """The audio of `stream` with its STREAMINFO, new comments and a cover."""
    assert stream[:4] == b"fLaC"
    at, info = 4, None
    while True:
        head, size = stream[at], int.from_bytes(stream[at + 1:at + 4], "big")
        if head & 0x7F == 0:
            info = stream[at + 4:at + 4 + size]
        at += 4 + size
        if head & 0x80:
            break
    comments = [f"{k}={v}".encode() for k, v in tags.items()]
    vc = struct.pack("<I", 9) + b"rvp-bench" + struct.pack("<I", len(comments))
    vc += b"".join(struct.pack("<I", len(c)) + c for c in comments)
    blocks = [(0, info), (4, vc)]
    if cover:
        mime = b"image/jpeg"
        blocks.append((6, struct.pack(">II", 3, len(mime)) + mime + struct.pack(">IIIIII", 0, 1000, 1000, 24, 0, len(cover)) + cover))
    out = b"fLaC"
    for i, (kind, body) in enumerate(blocks):
        last = 0x80 if i == len(blocks) - 1 else 0
        out += bytes([kind | last]) + len(body).to_bytes(3, "big") + body
    return out + stream[at:]


def main():
    out = os.path.abspath(sys.argv[1])
    total = int(sys.argv[2]) if len(sys.argv) > 2 else 10_000
    albums = (total + PER_ALBUM - 1) // PER_ALBUM
    tmp = out + ".parts"
    os.makedirs(tmp, exist_ok=True)
    os.makedirs(out, exist_ok=True)
    rng = random.Random(SEED)
    mp3s = [strip_id3(d) for d in tones(tmp, "mp3", ["-c:a", "libmp3lame", "-b:a", "128k", "-id3v2_version", "0"])]
    flacs = tones(tmp, "flac", ["-c:a", "flac"])
    ffmpeg("-f", "lavfi", "-i", f"gradients=s=1000x1000:seed={SEED}:n=8:speed=0.3:d=100000:r=1,format=yuv420p,noise=alls=16:all_seed={SEED}:allf=t",
           "-frames:v", str(albums), "-pix_fmt", "yuvj420p", "-q:v", "5", os.path.join(tmp, "cover%05d.jpg"))
    written = size = 0
    for a in range(albums):
        artist = f"{rng.choice(WORDS)} {rng.choice(WORDS)} {a // ALBUMS_PER_ARTIST:03d}"
        if a % ALBUMS_PER_ARTIST:
            artist = last_artist
        last_artist = artist
        album = f"{rng.choice(WORDS)} {rng.choice(WORDS)} {a:04d}"
        folder = os.path.join(out, artist, album)
        os.makedirs(folder, exist_ok=True)
        with open(os.path.join(tmp, f"cover{a + 1:05d}.jpg"), "rb") as f:
            cover = f.read()
        if a % 10 == 9:
            with open(os.path.join(folder, "cover.jpg"), "wb") as f:
                f.write(cover)
            cover = None
        is_flac = a % 4 == 3
        year, genre = str(rng.randint(1970, 2026)), rng.choice(GENRES)
        for n in range(1, PER_ALBUM + 1):
            if written == total:
                break
            title = f"{rng.choice(WORDS)} {rng.choice(WORDS)}"
            if is_flac:
                data = flac(rng.choice(flacs), dict(TITLE=title, ARTIST=artist, ALBUM=album, ALBUMARTIST=artist, DATE=year, GENRE=genre,
                                                    TRACKNUMBER=str(n), TRACKTOTAL=str(PER_ALBUM)), cover)
            else:
                data = id3(dict(TIT2=title, TPE1=artist, TALB=album, TPE2=artist, TDRC=year, TCON=genre, TRCK=f"{n}/{PER_ALBUM}"),
                           cover) + rng.choice(mp3s)
            with open(os.path.join(folder, f"{n:02d} {title}.{'flac' if is_flac else 'mp3'}"), "wb") as f:
                f.write(data)
            written += 1
            size += len(data)
    print(f"{written} tracks in {albums} albums, {size / 1e9:.2f} GB, seed {SEED}: {out}")


if __name__ == "__main__":
    main()

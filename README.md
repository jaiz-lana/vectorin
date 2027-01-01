<div align="center">

<img src="wwwroot/icon.svg" alt="Vectorin Logo" width="96" height="96">

# Vectorin

**Konverter raster-ke-vektor & editor Bézier lokal yang cepat, privat, dan *open source*.**

Dibangun dengan engine multi-core **Rust** — berjalan mulus di **Debian/Ubuntu** dan **Windows** melalui browser modern apa pun.

[![Rilis](https://img.shields.io/github/v/release/jaiz-lana/vectorin?style=flat-square&color=e8b880&label=Rilis)](https://github.com/jaiz-lana/vectorin/releases/latest)
[![License: MIT](https://img.shields.io/badge/Lisensi-MIT-32c653?style=flat-square)](LICENSE)
[![Built with Rust](https://img.shields.io/badge/Engine-Rust%20%2B%20Rayon-dea584?style=flat-square&logo=rust&logoColor=white)](Cargo.toml)
[![Platform](https://img.shields.io/badge/Platform-Web%20%7C%20Debian%20%7C%20Windows-2563eb?style=flat-square)](https://github.com/jaiz-lana/vectorin/releases/latest)
[![CI](https://img.shields.io/github/actions/workflow/status/jaiz-lana/vectorin/ci.yml?branch=main&style=flat-square&label=CI)](https://github.com/jaiz-lana/vectorin/actions)

<br>

[![Buka Versi Web](https://img.shields.io/badge/Buka_Versi_Web-e8b880?style=for-the-badge&logo=googlechrome&logoColor=24180a)](https://jaiz-lana.github.io/vectorin/)&nbsp;&nbsp;[![Unduh Desktop](https://img.shields.io/badge/Unduh_Desktop-29272d?style=for-the-badge&logo=github&logoColor=f3f0eb)](https://github.com/jaiz-lana/vectorin/releases/latest)

<br>

[![Fitur Utama](https://img.shields.io/badge/Fitur_Utama-1c1b1f?style=flat-square)](#fitur-utama) [![Web vs Desktop](https://img.shields.io/badge/Web_vs_Desktop-1c1b1f?style=flat-square)](#web-vs-desktop) [![Instalasi](https://img.shields.io/badge/Instalasi-1c1b1f?style=flat-square)](#instalasi) [![Pintasan](https://img.shields.io/badge/Pintasan-1c1b1f?style=flat-square)](#pintasan-keyboard)

</div>

---

## Sorotan Utama

- **100% Lokal & Privat** — Seluruh proses tracing berjalan di CPU Anda menggunakan Rust + `rayon`. Tidak ada gambar yang dikirim keluar tanpa persetujuan Anda.
- **Kualitas Desainer** — Kuantisasi warna OKLab, *sub-pixel analysis-by-synthesis*, dan kurva Bézier bersama (*shared-boundary*) yang bersih dengan jumlah titik optimal.
- **Ringan & Lintas Browser** — Single binary native dengan antarmuka ter-embed (`rust-embed`). Otomatis membuka jendela `--app=` pada Chromium/Chrome/Brave/Edge, atau tab biasa pada Firefox/LibreWolf/Zen.
- **5 Bahasa Bawaan** — Bahasa Indonesia *(default)*, English, العربية *(RTL penuh)*, 日本語, dan 简体中文.

---

## Fitur Utama

| Kategori | Kemampuan |
|---|---|
| **Engine Tracing Rust** | Multi-core `rayon`, deteksi otomatis (*Anti-Aliased*, *Hard-Edge*, *Photo*), mode *Cepat* & *Akurasi tertinggi*, palet OKLab 1–24 warna, batas aman 16 MP |
| **Preset Desainer 1-Klik** | **Logo / Ikon**, **Sketsa**, **Foto**, dan **Pixel Art** dengan metrik langsung (bentuk, titik, warna, estimasi ukuran SVG) |
| **Editing Segmen** | Alat *Zap*, *Fill*, *Pencil*, dan *Pick Color* langsung di peta segmen sebelum membentuk kurva |
| **Editor Vektor Lengkap** | *Select*, *Pan*, *Pen Bézier*, *Shape* (Rect/Ellipse/Triangle/Star), *Text* BiDi/RTL ke kurva Bézier, *Node*, *Boolean* (*Union/Subtract/Intersect/Exclude*), *Layers*, & Undo/Redo |
| **Proyek & Pemulihan** | Simpan/buka proyek editable **`.vectorin`** (`Ctrl+Shift+S`) + pemulihan draf otomatis bila tab tertutup |
| **Import & Export** | **Import**: PNG, JPG, GIF, BMP, WebP, TIFF, ICO, SVG, PSD, `.vectorin` · **Export**: SVG, PDF, EPS, AI, DXF *(Splines & Polylines)*, EMF, PNG, JPG |
| **Batch Folder** | Drag-and-drop folder rekursif dengan antrean, progress bar, dan ekspor tanpa menimpa file |
| **AI Vektor *(Opsional)*** | Nonaktif secara default; mendukung OpenAI, Gemini, Anthropic, OpenRouter, & Custom (Ollama/Groq/DeepSeek). API key disimpan aman di **OS Keyring** (fallback `0600`) |

---

## Web vs Desktop

| Fitur | Versi Web ([Buka](https://jaiz-lana.github.io/vectorin/)) | Desktop (`.deb` / `.exe`) |
|---|---|---|
| **Engine Tracing** | WASM single-thread (maks **2 MP**) | Native multi-core `rayon` (maks **16 MP**) |
| **Preset Desainer & Editor Bézier** | Ya | Ya |
| **Semua 8 Format Ekspor & `.vectorin`** | Ya | Ya |
| **5 Bahasa (incl. Arab RTL) & Tema** | Ya | Ya |
| **Asisten AI Vektor (OS Keyring)** | — | Ya |
| **Batch Folder & Font Sistem (BiDi)** | — | Ya |

---

## Instalasi

### Debian / Ubuntu (`.deb`)

Unduh paket `.deb` terbaru dari [halaman Rilis terbaru](https://github.com/jaiz-lana/vectorin/releases/latest), lalu jalankan:

```bash
sudo dpkg -i vectorin_*_amd64.deb
sudo apt-get install -f
```

### Windows 64-bit (`.exe`)

Unduh dan jalankan installer `Vectorin-Setup-*.exe` dari [halaman Rilis terbaru](https://github.com/jaiz-lana/vectorin/releases/latest).

### Build dari Source

```bash
git clone https://github.com/jaiz-lana/vectorin.git
cd vectorin
cargo run --release
```

<details>
<summary><b>Dependensi Sistem Build di Debian/Ubuntu</b></summary>

```bash
sudo apt update && sudo apt install -y \
  build-essential pkg-config libssl-dev \
  libfontconfig1-dev libgtk-3-dev libglib2.0-dev \
  libdbus-1-dev xdg-utils xdg-desktop-portal dpkg-dev
```

Untuk membuat paket `.deb` sendiri:
```bash
./packaging/debian/build-deb.sh
```
</details>

---

## Opsi CLI

```bash
vectorin                        # Jalankan & buka di browser default
vectorin gambar.png             # Buka langsung gambar / proyek .vectorin
vectorin --serve --port 47813   # Mode server lokal saja
vectorin --browser firefox      # Paksa browser tertentu
vectorin --no-app               # Selalu buka sebagai tab biasa
vectorin --new-instance         # Jalankan instance terpisah
vectorin --no-auto-exit         # Nonaktifkan auto-shutdown saat tab ditutup
```

---

## Pintasan Keyboard

| Pintasan | Aksi | Pintasan | Aksi |
|---|---|---|---|
| `V` / `H` | Select / Pan | `Ctrl+Z` / `Ctrl+Y` | Undo / Redo |
| `P` / `S` / `T` | Pen / Shape / Text | `Ctrl+O` / `Ctrl+S` | Buka / Simpan |
| `A` | Edit Node / Path | `Ctrl+Shift+S` | Simpan Proyek (`.vectorin`) |
| `B` *(tahan)* | Lihat gambar asli | `Ctrl+E` | Ekspor |
| `Ctrl+D` | Duplikat objek | `Ctrl+0` | Pas ke layar (*Fit*) |
| `Ctrl+]` / `Ctrl+[` | Maju / mundur layer | `← ↑ ↓ →` | Geser objek (10× dengan `Shift`) |

---

## Lisensi

Proyek ini berlisensi **MIT** — lihat [LICENSE](LICENSE) dan [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md).

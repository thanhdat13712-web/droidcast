# droidcast-rs

Ứng dụng chiếu màn hình Android lên Linux qua USB với độ trễ cực thấp (`<20ms`) kết hợp bộ ánh xạ phím/chuột (**Keymapper**) chuyên dụng cho game FPS/TPS (tối ưu sẵn cho Free Fire), viết bằng **Rust**.

---

## Giới thiệu & Tính năng nổi bật

- **Chiếu màn hình siêu mượt qua USB:** Kết nối trực tiếp qua ADB + `scrcpy-server` v3.3.4, mặc định xuất khung hình độ phân giải cao (`--max-size 1920`, tương đương `1920x864` trên màn 20:9) ở mức **16 Mbps**, giải mã H.264 bằng FFmpeg với **Zero-Alloc Frame Pool** (tái sử dụng bộ đệm khung hình YUV420P) và render phần cứng bằng SDL2 trên Wayland.
- **Keymapper chuyên dụng cho FPS/TPS (Free Fire):**
  - **MouseLook an toàn:** Tự động neo và reset con trỏ cảm ứng trong vùng an toàn (`bound_radius_nx/ny`), hỗ trợ flick nhanh mà không bị kẹt mép màn hình.
  - **Drag-on-Fire (`fire_drag`):** Vừa giữ chuột trái (`LMB`) để bắn vừa kéo tâm (drag-headshot) hoặc vuốt đặt bom keo trực tiếp trên nút bắn mà không xung đột với `MouseLook` hay giữ chuột phải (`RMB`) mở ống ngắm.
  - **Độ nhạy kéo tâm riêng & Bộ lọc chống rung EMA (`fire_smoothing`):** Tùy chỉnh `fire_sensitivity_x` / `fire_sensitivity_y` độc lập với độ nhạy xoay góc nhìn và lọc nhiễu rung tay ngang bằng bộ lọc trung bình động hàm mũ (EMA) không gây trễ tâm.
  - **SOCD cho cụm phím `WASD`:** Chuyển hướng trái/phải hoặc tiến/lùi tức thì không cần nhấc ngón tay ảo, kết hợp `LShift` để tăng bán kính cần điều khiển (chạy nhanh).
- **Trình chỉnh sửa HUD trực quan (`F3`):** Kéo thả vị trí nút, thêm/xóa phím và phóng to/thu nhỏ vòng `WASD`/`LOOK` ngay trên màn hình game, bật/tắt lớp phủ HUD bán trong suốt (`F2`), tải lại cấu hình nóng (`F5`) không cần khởi động lại.
- **Chặn lỗi nuốt phím của bộ gõ trên Wayland:** Tự động loại bỏ `SDL_IM_MODULE`, đặt `SDL_IME_SHOW_UI=0` và tắt text-input của SDL2 để Fcitx5/IBus không nuốt phím chữ khi đang chơi game.

---

## Yêu cầu hệ thống

- **Hệ điều hành:** Linux (khuyến nghị Fedora hoặc Ubuntu/Debian chạy Wayland; có hỗ trợ fallback sang X11).
- **Rust toolchain:** Phiên bản **Rust >= 1.85** (dự án sử dụng **Rust Edition 2024**; khuyến nghị cài qua `rustup`).
- **Thư viện hệ thống:** ADB (`android-tools` / `adb`), FFmpeg dev libraries (`libavcodec`, `libavformat`, `libavutil`, `libswscale`), SDL2 dev libraries, `clang` và `pkg-config`.
- **Thiết bị Android:** Đã bật **USB Debugging** và sử dụng cáp USB truyền dữ liệu tốt.

---

## Hướng dẫn cài đặt & biên dịch (Build from Source)

### 1. Trên Fedora (41–45+)

Cài đặt các gói hệ thống cần thiết bằng `dnf`:

```bash
sudo dnf install -y \
  android-tools \
  clang \
  pkgconf-pkg-config \
  SDL2-devel \
  ffmpeg-free-devel
```

> **Lưu ý trên Fedora:**
> - Trên các bản Fedora mới dùng Wayland, `SDL2-devel` có thể được cung cấp bởi gói `sdl2-compat-devel` (tương thích hoàn toàn, `dnf install SDL2-devel` sẽ tự chọn hoặc bạn có thể cài trực tiếp `sdl2-compat-devel`).
> - Nếu bạn đã kích hoạt kho **RPM Fusion**, có thể dùng `ffmpeg-devel` thay cho `ffmpeg-free-devel`.
> - Bạn có thể cài Rust qua `sudo dnf install -y rust cargo` (nếu phiên bản Rust trong kho >= 1.85), hoặc cài bản mới nhất bằng `rustup`:
>   ```bash
>   curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh
>   source "$HOME/.cargo/env"
>   ```

### 2. Trên Ubuntu / Debian (22.04 / 24.04+)

Cài đặt `adb`, trình biên dịch và các thư viện dev (`SDL2`, `FFmpeg`):

```bash
sudo apt update
sudo apt install -y \
  adb \
  build-essential \
  clang \
  pkg-config \
  libsdl2-dev \
  libavcodec-dev \
  libavformat-dev \
  libavutil-dev \
  libswscale-dev \
  curl
```

Cài đặt Rust toolchain (bản mới nhất hỗ trợ Edition 2024) thông qua `rustup`:

```bash
curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh
source "$HOME/.cargo/env"
```

### 3. Biên dịch ứng dụng

```bash
git clone <URL-repo-của-bạn> droidcast-rs
cd droidcast-rs
cargo build --release
```

File thực thi sau khi biên dịch sẽ nằm tại `./target/release/droidcast-rs`.

---

## Hướng dẫn sử dụng

### 1. Chuẩn bị điện thoại Android

1. Trên điện thoại, vào **Cài đặt (Settings) -> Giới thiệu điện thoại (About phone)** và chạm 7 lần vào **Số bản dựng (Build number)** để bật **Tùy chọn nhà phát triển (Developer options)**.
2. Vào **Tùy chọn nhà phát triển**, bật **Gỡ lỗi USB (USB Debugging)**.
3. Cắm cáp USB kết nối điện thoại với máy Linux, chọn chế độ USB là **Truyền tệp (File Transfer / MTP)** (nếu máy hỏi) và nhấn **Cho phép (Allow)** trên hộp thoại xác nhận khóa RSA.
4. Kiểm tra kết nối ADB từ terminal:
   ```bash
   adb devices
   ```
   Đảm bảo thiết bị hiển thị trạng thái `device` (không phải `unauthorized` hay `offline`).

### 2. Chạy ứng dụng

Chạy từ **thư mục gốc của dự án** (để ứng dụng nạp đúng `assets/scrcpy-server` và `profiles/free_fire.toml`):

```bash
./target/release/droidcast-rs
```

Hoặc tùy chỉnh độ phân giải, bitrate và profile:

```bash
./target/release/droidcast-rs --config profiles/free_fire.toml --max-size 1920 --bitrate-mbps 16
```

Khi cần kiểm tra log chi tiết, chạy kèm biến môi trường `RUST_LOG`:

```bash
RUST_LOG=debug ./target/release/droidcast-rs
```

### 3. Danh sách cờ dòng lệnh (CLI Flags)

| Cờ (Flag) | Mặc định | Mô tả |
| :--- | :--- | :--- |
| `--config <path>` | `profiles/free_fire.toml` | Đường dẫn tới file cấu hình keymap TOML. |
| `--max-size <u16>` | `1920` | Chiều dài tối đa của khung hình video (pixel). |
| `--bitrate-mbps <u32>` | `16` | Tốc độ bit video H.264 tính theo Mbps. |
| `--max-fps <u16>` | `0` | Giới hạn FPS thu từ `scrcpy-server` (`0` = không giới hạn). |
| `--vsync` | `false` | Bật đồng bộ dọc SDL2 Wayland VSync (giảm xé hình, tăng nhẹ độ trễ). |
| `--no-codec-opts` | `false` | Tắt tùy chọn MediaCodec độ trễ thấp (`low-latency:int=1,priority:int=0`). |
| `-h`, `--help` | — | Hiển thị bảng trợ giúp CLI và phím tắt. |

### 4. Bảng phím tắt (Hotkeys)

| Phím tắt | Chức năng |
| :--- | :--- |
| `F1` / `RCtrl` | Bật / tắt **Shooting Mode** (khóa chuột tương đối + kích hoạt keymap; tùy biến được qua `toggle_keys`). |
| `F2` | Bật / tắt lớp phủ **HUD** bán trong suốt hiển thị vị trí các nút. |
| `F3` | Bật / tắt **Trình chỉnh sửa HUD trực quan** (tự động bật HUD và thoát Shooting Mode). |
| `F5` | Tải lại cấu hình TOML nóng (**hot-reload**) ngay lập tức. |
| `Ctrl+S` | Lưu cấu hình HUD hiện tại xuống file TOML (hoạt động ở Edit Mode hoặc Cursor Mode). |
| `Esc` | Thoát Shooting Mode, hoặc hủy thao tác gán phím / thoát Edit Mode. |
| `Ctrl+Q` | Thoát ứng dụng (hoạt động ở Cursor Mode hoặc Edit Mode). |

### 5. Chỉnh sửa HUD trực quan bằng `F3`

1. Nhấn **`F3`** để vào chế độ `EDIT HUD` (cửa sổ sẽ hiển thị lớp phủ các nút và vòng điều khiển).
2. **Di chuyển nút:** Nhấn giữ **chuột trái** lên bất kỳ nút phím, nút bắn (`LMB`), nút ngắm (`RMB`), vòng `WASD` hoặc khung `LOOK` rồi kéo tới vị trí mong muốn trên HUD game.
3. **Thêm hoặc dời nhanh nút phím:** Nhấp **chuột phải** vào vị trí trống muốn gán -> nhấn phím tương ứng trên bàn phím:
   - Nếu phím chưa có, hệ thống sẽ tạo nút mới tại vị trí đó.
   - Nếu phím đã tồn tại, nút sẽ tự động di chuyển tới vị trí mới (không tạo trùng).
   - Nhấn `Esc` để hủy thao tác chọn vị trí. Các phím hệ thống/di chuyển (`W`, `A`, `S`, `D`, `F1`, `F2`, `F3`, `F5`) được giữ riêng và không gán đè được.
4. **Xóa nút phím:** Nhấp chuột trái chọn nút phím cần bỏ, sau đó nhấn **`Delete`** hoặc **`Backspace`**.
5. **Chỉnh kích thước vùng `WASD` / `LOOK`:** Chọn hoặc đưa con trỏ chuột lên vòng `WASD` hoặc khung `LOOK`, rồi lăn **con lăn chuột** để phóng to/thu nhỏ (`±5%` mỗi nấc).
6. **Lưu cấu hình:** Nhấn **`Ctrl+S`** để lưu xuống file TOML (sẽ hiện thông báo `SAVED PROFILE`), rồi nhấn **`F3`** hoặc **`Esc`** để thoát chế độ chỉnh sửa.

### 6. Tinh chỉnh kéo tâm & chống rung trong `profiles/free_fire.toml`

Mở file [profiles/free_fire.toml](profiles/free_fire.toml) để tinh chỉnh độ nhạy chuột và bộ lọc kéo tâm:

```toml
[mouse_look]
sensitivity_x = 1.25
sensitivity_y = 1.45
reset_delay_us = 2500
anchor_jitter_px = 2

[mouse_buttons]
fire_drag = true
fire_sensitivity_x = 0.875
fire_sensitivity_y = 1.45
fire_smoothing = 0.35
```

- **`fire_drag`:** `true` cho phép vừa giữ chuột trái bắn vừa kéo tâm (hoặc vuốt đặt bom keo); đặt `false` nếu muốn giữ nguyên hành vi chạm tĩnh vào nút bắn.
- **`fire_sensitivity_x` / `fire_sensitivity_y`:** Độ nhạy riêng khi đang giữ `LMB`. Giá trị `0.875` (bằng ~70% `sensitivity_x`) giúp hạn chế rung ngang khi bạn kéo thẳng lên để bắt tâm vào đầu (drag-headshot), trong khi `fire_sensitivity_y = 1.45` giữ nguyên lực kéo dọc. Nếu xóa hoặc comment 2 dòng này, ứng dụng sẽ tự dùng lại `sensitivity_x/y` của `[mouse_look]`.
- **`fire_smoothing`:** Hệ số lọc chống rung EMA trong khoảng `[0.0, 0.85]`:
  - `0.0`: Tắt bộ lọc (dữ liệu chuột thô).
  - `0.35` (mặc định): Khử rung tay nhẹ mà vẫn giữ phản hồi kéo tâm tức thì.
  - Giá trị cao hơn (tối đa `0.85`): Mượt hơn nhưng độ trễ chuyển động tăng theo.

Sau khi sửa file TOML, lưu lại và nhấn **`F5`** trực tiếp trong cửa sổ `droidcast-rs` để áp dụng ngay.

---

## Xử lý lỗi thường gặp (Troubleshooting)

### 1. Lỗi `no devices/emulators found` hoặc `unauthorized`
- Kiểm tra lại cáp USB (ưu tiên cổng USB gắn trực tiếp trên bo mạch chủ/laptop và cáp hỗ trợ truyền dữ liệu, tránh cáp chỉ sạc).
- Khởi động lại ADB daemon và kiểm tra lại:
  ```bash
  adb kill-server && adb start-server && adb devices
  ```
- Nếu vẫn hiện `unauthorized`, hãy rút cáp, tắt rồi bật lại **USB Debugging** (hoặc chọn **Revoke USB debugging authorizations**) trên điện thoại, cắm lại và nhấn **Allow**.

### 2. Xé hình, đen màn hình hoặc lỗi bộ mã hóa MediaCodec
- Nếu gặp hiện tượng khựng/xé hình trên Wayland, thử bật VSync:
  ```bash
  ./target/release/droidcast-rs --vsync
  ```
- Một số dòng máy Android không tương thích với `video_codec_options` low-latency; hãy chạy kèm `--no-codec-opts`:
  ```bash
  ./target/release/droidcast-rs --no-codec-opts
  ```
- Nếu gặp sự cố hiển thị cửa sổ Wayland, thử ép SDL2 chạy qua XWayland/X11:
  ```bash
  SDL_VIDEODRIVER=x11 ./target/release/droidcast-rs
  ```

### 3. Khuyến nghị tắt Mouse Acceleration trên GNOME
Để cảm giác xoay tâm và kéo tâm đồng nhất theo khoảng cách di chuột thực tế, hãy chuyển hồ sơ gia tốc chuột sang **Flat** trên GNOME:

- Mở **Settings -> Mouse & Touchpad -> Mouse Acceleration -> Flat**, hoặc chạy lệnh:
  ```bash
  gsettings set org.gnome.desktop.peripherals.mouse accel-profile 'flat'
  ```

---

## Bản quyền & Ghi nhận (Credits)

- Mã nguồn `droidcast-rs` được phát hành theo giấy phép **MIT License** — xem chi tiết tại [LICENSE](LICENSE).
- Dự án sử dụng `scrcpy-server` (**v3.3.4**) từ [Genymobile/scrcpy](https://github.com/Genymobile/scrcpy), phát hành theo giấy phép **Apache License 2.0**.
- Xây dựng trên nền hệ sinh thái mã nguồn mở Rust & C: `tokio`, `ffmpeg-next`, `sdl2`, `serde`, `toml`.

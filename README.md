# TVU Record

Ứng dụng ghi màn hình/cửa sổ dành cho Windows, viết bằng Rust và chạy độc lập với KaraokeApp.

## Cách chạy

### Chạy từ gói ZIP

1. Tải `tvu-record-<version>-windows-x64.zip` trong **Assets** tại [GitHub Releases](https://github.com/tanmaiii/tvu-record/releases). Hai mục **Source code** chỉ chứa mã nguồn.
2. Giải nén toàn bộ ZIP rồi mở `tvu-record.exe`.
3. Giữ nguyên `runtime` và `models` bên cạnh `.exe`. Gói đầy đủ đã kèm FFmpeg, Whisper CLI/DLL và model; không cần cài Rust, .NET hoặc Python.

### Build và chạy từ mã nguồn

Yêu cầu Windows 10/11 x64 hỗ trợ Windows Graphics Capture, Rust toolchain MSVC và Visual Studio Build Tools với workload **Desktop development with C++**, kèm Windows SDK. Cần Internet để tải thư viện và tài nguyên lần đầu.

Mở PowerShell và chạy (thay đường dẫn nếu dự án nằm ở nơi khác):

```powershell
cd D:\workspace\tvu-record
powershell -ExecutionPolicy Bypass -File .\scripts\build-release.ps1
.\target\release\tvu-record.exe
```

Script tự cài Whisper CLI/model và FFmpeg nếu thiếu, chạy `cargo build --release --locked`, rồi chép tài nguyên vào `target\release`. Những lần sau dùng lại dữ liệu đã tải.

Để cài từng thành phần và chạy bản phát triển:

```powershell
cd D:\workspace\tvu-record
# Ghép tiếng vào video và nối các đoạn ghi:
powershell -ExecutionPolicy Bypass -File .\scripts\setup-ffmpeg.ps1
# Nhận dạng tiếng nói để xuất SRT:
powershell -ExecutionPolicy Bypass -File .\scripts\setup-whisper.ps1
cargo run --locked
```

Sau khi cài đủ tài nguyên, có thể chỉ build và chạy Release:

```powershell
cargo build --release --locked
.\target\release\tvu-record.exe
```

`cargo build` trực tiếp chỉ biên dịch, không tải hoặc chép runtime/model. Khi chạy trên máy phát triển, ứng dụng cũng tìm tài nguyên trong thư mục dự án. Để mang sang máy khác, dùng script build/đóng gói và chép đủ cấu trúc từ `target\release`:

```text
tvu-record.exe
runtime/
  ffmpeg/                 (giữ toàn bộ thư mục, gồm bin/ffmpeg.exe và bin/ffprobe.exe)
  whisper/Release/        (Whisper CLI và các DLL)
models/
  ggml-base.bin
```

Model không nhúng vào `.exe`. Sau khi có đủ tài nguyên, nhận dạng SRT chạy offline. `ExecutionPolicy Bypass` ở các lệnh trên chỉ áp dụng cho tiến trình PowerShell được gọi, không đổi chính sách lâu dài của máy.

### Ghi hình và xuất SRT

1. Chọn thư mục lưu, tick màn hình/cửa sổ cần ghi; bấm tên nguồn để xem trước.
2. Chọn FPS ghi. Bật **Ghi âm thanh** và chọn tiếng máy hoặc micro nếu cần tiếng.
3. Bật **Xuất lời nói ra SRT có thời gian** và chọn ngôn ngữ nếu cần phụ đề.
4. Bắt đầu ghi. Khi dừng, đợi ghép video và nhận dạng hoàn tất trước khi đóng ứng dụng.
5. Mở thư mục kết quả để lấy video và phụ đề cùng tên.

### Lỗi thiếu công cụ và phục hồi phiên

**Thiếu Whisper CLI/model:** chạy `setup-whisper.ps1` như trên. Kiểm tra có cả `runtime\whisper\Release\whisper-cli.exe` và `models\ggml-base.bin`. Với bản portable, giữ đủ tài nguyên cạnh `.exe`.

**Thiếu FFmpeg để ghép âm thanh:** chạy `setup-ffmpeg.ps1` như trên, rồi kiểm tra:

```powershell
.\runtime\ffmpeg\bin\ffmpeg.exe -version
.\runtime\ffmpeg\bin\ffprobe.exe -version
```

Nếu script báo **API rate limit exceeded**, GitHub đang giới hạn lượt gọi API. Thử lại sau hoặc dùng gói ZIP đầy đủ đã kèm FFmpeg. Cài FFmpeg trong `PATH` chưa đủ: bản hiện tại tìm tại `runtime\ffmpeg\bin` trong thư mục ứng dụng hoặc dự án.

**Tải model bị chậm hoặc gián đoạn:** chạy `setup-whisper.ps1` trước để tạo thư mục và cài CLI. Nếu bước tải model chưa hoàn tất, dừng script bằng Ctrl+C rồi tải lại bằng:

```powershell
curl.exe --fail --location --retry 3 --output .\models\ggml-base.bin.downloading "https://huggingface.co/ggerganov/whisper.cpp/resolve/main/ggml-base.bin"
if ($LASTEXITCODE -eq 0) {
    Move-Item -LiteralPath .\models\ggml-base.bin.downloading -Destination .\models\ggml-base.bin -Force
}
```

Sau khi bổ sung công cụ/model, không cần build lại ứng dụng.

**Phiên ghi đã báo lỗi ghép:** giữ nguyên thư mục `Recording_<timestamp>`, các file `.partial.mp4`, `.wav` và dữ liệu phục hồi. Cài đủ công cụ, chọn **Phục hồi phiên ghi dang dở…**, chọn thư mục phiên (ví dụ `D:\Recording_1796607325534`) rồi đợi hoàn tất. Không xóa file tạm trước khi phục hồi xong.

## Đóng gói và phát hành trên GitHub

Tạo gói portable cho người dùng Windows x64:

```powershell
powershell -ExecutionPolicy Bypass -File .\scripts\package-release.ps1
```

Kết quả: `dist/tvu-record-<version>-windows-x64.zip` và file kiểm tra SHA256. ZIP chứa ứng dụng, Whisper CLI/DLL, model, FFmpeg, hướng dẫn và giấy phép đi kèm. Người dùng giải nén toàn bộ rồi mở `tvu-record.exe`, không cần cài Rust hoặc tải model riêng. Không đưa model vào Git; đính kèm ZIP trong GitHub Releases.

Workflow `.github/workflows/release.yml` chạy trên Windows, kiểm tra bằng `cargo test --locked`, build và đóng gói. Có thể chạy thủ công tại **Actions → Package Windows release → Run workflow**, rồi tải gói trong phần Artifacts của lần chạy.

Để tạo bản phát hành, commit và push các thay đổi trước, sau đó đẩy tag trùng phiên bản trong `Cargo.toml`:

```powershell
git tag v0.1.3
git push origin v0.1.3
```

Workflow đính kèm ZIP và SHA256 vào bản phát hành của tag nếu đã có; nếu chưa có thì tạo **bản nháp** tại https://github.com/tanmaiii/tvu-record/releases. Mở đúng bản nháp do Actions tạo, tải ZIP xuống và thử ghi hình, âm thanh, xuất SRT, sau đó chọn **Publish release**. Không tạo thêm bản phát hành trống cùng tag. Người dùng tải file `tvu-record-<version>-windows-x64.zip` trong **Assets**; hai mục **Source code** chỉ chứa mã nguồn. Các lần phát hành tiếp theo cần tăng `version` trong `Cargo.toml` và dùng tag mới tương ứng.

Gói hiện chưa có chữ ký số hoặc bộ cài; Windows có thể hiển thị cảnh báo ứng dụng chưa được nhận diện. Cần kiểm tra trên máy Windows khác trước khi công bố. Quy trình đóng gói cần Internet để tải tài nguyên và giấy phép.

## Tính năng ứng dụng

- Bố cục hai cột: bảng nguồn ghi (độ phân giải/vị trí) bên trái, xem trước bên phải; nhóm âm thanh/FPS và nút điều khiển phía dưới. Có tab màn hình/cửa sổ và chọn tất cả màn hình.
- FPS có thể chọn 15/24/30/60; giới hạn tần suất capture và cấu hình encoder, không đảm bảo FPS cố định khi nguồn ít thay đổi.
- Giao diện native egui, nền tối, dùng font Segoe UI của Windows để hỗ trợ tiếng Việt (dự phòng Arial/Tahoma).
- Tick một hoặc nhiều màn hình/cửa sổ trong danh sách; bấm tên nguồn để xem trước trực tiếp, tối đa 30 lần/giây, cập nhật giao diện khi có khung hình mới.
- Chọn thư mục lưu; ứng dụng tạo `Recording_<timestamp>`. Khi dừng, tự ghép thành một video dài cho mỗi nguồn: `screen_01.mp4`, `screen_02.mp4`… Trong lúc ghi vẫn tạo các đoạn tạm 15 phút để bảo vệ dữ liệu. Chỉ xóa các đoạn tạm sau khi mọi video dài đã được lưu và ghi nhận hoàn tất.
- Các nguồn được ghi bằng H.264 và đồng thời thành các file riêng, chưa ghép vào một video hoặc đồng bộ chính xác từng frame. Bản ghi HEVC của phiên bản cũ vẫn có thể phục hồi bằng FFmpeg mà không mã hóa lại phần hình.
- Xem trước tạm dừng trong lúc ghi để giảm tải.
- Thu một WAV PCM16 stereo 48 kHz chung cho các màn hình trong mỗi đoạn 15 phút (khoảng 173 MB/đoạn). Khi chuyển đoạn hoặc dừng, FFmpeg ghép WAV vào từng video, bù độ lệch theo timestamp QPC. Phần hình được sao chép nguyên trạng, chỉ mã hóa âm thanh sang AAC.
- FFmpeg bản LGPL nằm trong `runtime/ffmpeg`, kèm giấy phép và thông tin nguồn. Script build và đóng gói tự tải và kèm thư mục này. Đợi trạng thái đã lưu trước khi mở file.
- Các gói âm thanh được nối theo vị trí mẫu của thiết bị để tránh chèn/cắt mẫu do dao động timestamp. Timestamp QPC dùng để đặt mốc ban đầu và đồng bộ lại khi thiết bị báo gián đoạn; khoảng dữ liệu thực sự bị mất vẫn được bù bằng im lặng.
- Chỉ xóa WAV/bản hình tạm sau khi hoàn tất; nếu thu âm hoặc ghép lỗi, báo đường dẫn file tạm để có thể phục hồi. File đầu ra cũ chỉ được thay thế sau khi ghép thành công.
- Capture và mã hóa chạy ở luồng riêng; giao diện hiển thị trạng thái và thời gian.
- Dừng ghi trước khi hoàn tất file; đóng giao diện trong lúc ghi sẽ yêu cầu dừng và chờ lưu.
- Mở thư mục chứa video vừa lưu.
- Nếu nguồn đổi kích thước trong khi ghi, kết thúc phiên và báo lỗi thay vì gửi khung hình sai kích thước vào encoder.

## Nhận dạng lời nói và xuất SRT

- Bật **Ghi âm thanh**, chọn tiếng máy hoặc micro, rồi bật **Xuất lời nói ra SRT có thời gian**. Chọn Tiếng Việt, Tiếng Anh hoặc tự nhận ngôn ngữ trước khi bắt đầu ghi.
- `transcript.srt` được cập nhật ngay trong lúc ghi, theo từng khoảng âm thanh 10 giây cộng thời gian xử lý. Mốc thời gian tính từ âm thanh đầu phiên.
- `part_00001.srt` có mốc tương đối theo đoạn âm thanh; `screen_01_part_00001.srt` tương ứng từng video và bù độ lệch thời điểm bắt đầu hình/tiếng. Có thể mở video cùng phụ đề trùng tên trong trình phát hỗ trợ SRT.
- Khi dừng, đợi nhận dạng và lưu hoàn tất để xuất cả phần âm thanh cuối. Nút **Mở vị trí file SRT** dẫn đến file của phiên.
- Video dài có phụ đề cùng tên (`screen_01.srt`), được ghép theo thời lượng thực tế của từng đoạn video để giữ đúng mốc thời gian sau khi nối. `transcript.srt` vẫn giữ timeline âm thanh toàn phiên.
- Video dài được lưu trước khi chờ nhận dạng hoàn tất. Lỗi SRT không chặn ghép video; giữ các đoạn tạm và WAV còn cần thiết để phục hồi phụ đề sau. Khi phục hồi, video đã ghép được giữ nguyên, chỉ cập nhật SRT. Ký tự Unicode không hợp lệ trong kết quả Whisper được thay bằng `�` để tránh dừng cả phiên nhận dạng; cần kiểm tra lại các từ đó.
- Nhận dạng bằng Whisper chạy tại máy, không gửi âm thanh lên dịch vụ. Cần tải runtime/model một lần bằng `powershell -ExecutionPolicy Bypass -File .\scripts\setup-whisper.ps1`; sau đó có thể chạy offline.
- Khi mang ứng dụng sang máy khác, chép cả thư mục `runtime/whisper/Release` (CLI và DLL) và `models/ggml-base.bin` bên cạnh executable, giữ nguyên cấu trúc thư mục.
- Nhận dạng dùng thêm CPU. Model base có thể nhận sai, nhất là giọng hát, tiếng ồn hoặc từ nằm ở ranh giới 10 giây; cần kiểm tra nội dung trước khi sử dụng. Chưa có khung hiển thị lời trực tiếp trong giao diện.
- WAV chỉ được xóa khi cả ghép video và nhận dạng đã xong. Nếu nhận dạng lỗi, giữ WAV và tiến độ để thử lại qua chức năng phục hồi phiên. Các SRT lưu bằng UTF-8.

```powershell
# Kiểm tra nhận dạng thật, cập nhật SRT trước khi kết thúc âm thanh và phục hồi:
cargo test writes_srt_before_capture_ends_and_resumes_without_duplicates -- --ignored --nocapture
```

## Giới hạn hiện tại

- Chọn một nguồn âm thanh: không thu, tiếng máy (WASAPI loopback), hoặc micro. Có thiết bị mặc định và danh sách thiết bị cụ thể. Chưa trộn đồng thời micro và tiếng máy.
- Bật **Ghi âm thanh** và chọn thiết bị để xem mức âm thanh trực tiếp ngay cả khi chưa bấm ghi. Xem mức âm thanh không tạo file âm thanh hoặc phụ đề. Đổi thiết bị hoặc bấm **Làm mới** sẽ cập nhật nguồn theo dõi; khi bắt đầu ghi, đồng hồ mức âm thanh chuyển sang dữ liệu của phiên ghi.
- Chưa có tạm dừng, phím tắt toàn cục, chọn vùng hoặc tùy chỉnh bitrate.
- Ghi nhiều nguồn dùng thêm tài nguyên GPU/encoder; số nguồn thực tế phụ thuộc máy. Nếu một nguồn lỗi, ứng dụng yêu cầu dừng các nguồn còn lại, giữ các file hoàn tất và báo lỗi.
- WAV được chia đoạn nên không tích tụ thành một WAV dài nhiều giờ.
- Bộ đếm thể hiện thời gian phiên ghi, không phải phép đo thời lượng chính xác của file.
- Cần thử trên máy thật để xác nhận codec, độ mượt, DPI, nhiều màn hình và hành vi khi nguồn bị thu nhỏ/đóng. Chưa có số đo RAM/CPU so với C#.

## Ghi dài và phục hồi

- Sau khi dừng và hoàn tất xử lý, nhật ký JSON, tiến độ nhận dạng, phụ đề theo đoạn âm thanh và SRT trống được gom vào `_internal`. Video và SRT có nội dung dùng cho phát lại nằm ở thư mục chính. File khóa phiên được ẩn; không xóa `_internal` nếu còn cần phục hồi. Bản mới tự đưa dữ liệu nội bộ về vị trí làm việc khi phục hồi.
- Đoạn mới bắt đầu trong khi đoạn trước được lưu/ghép. Do khởi tạo lại phiên capture, có thể có khoảng hở nhỏ ở ranh giới; chưa bảo đảm liên tục chính xác từng frame.
- Chỉ giữ một nhóm đoạn đang chờ ghép. Nếu nhóm trước chưa xong ở ranh giới kế tiếp, dừng có kiểm soát thay vì tích tụ vô hạn. Các phép ghép chạy tuần tự để giới hạn tải xử lý.
- Kiểm tra dung lượng mỗi 2 giây, dự trữ ít nhất 1 GB cộng dung lượng bản hình đang chờ ghép. Lúc bắt đầu yêu cầu thêm không gian ước tính cho một đoạn ở bitrate 15 Mbps mỗi nguồn.
- Theo dõi private memory, dừng nếu vượt 2 GB + 256 MB mỗi nguồn (không phải giới hạn tổng RAM/GPU toàn máy).
- Giữ máy và màn hình thức trong lúc ghi/ghép bằng power request riêng; tự trả lại khi luồng kết thúc. Không ngăn được người dùng tắt máy, ngủ thủ công hoặc mất điện.
- `session.json` và từng `*.segment.json` được cập nhật bằng thay thế file nguyên tử. Âm thanh có timestamp riêng và checkpoint header WAV mỗi 5 giây.
- Danh mục phiên lưu tại `%LOCALAPPDATA%\RustRecorder\sessions`. Khi mở lại ứng dụng, tự thử phục hồi phiên chưa xong; khóa độc quyền ngăn can thiệp phiên đang hoạt động ở instance khác. Có nút **Phục hồi phiên ghi dang dở…** để chọn thư mục thủ công.
- Phục hồi được bản hình MP4 đã có metadata nhưng chưa ghép hoặc chưa đổi tên. File đang encode khi bị mất điện có thể thiếu `moov` và **không thể tự phục hồi**; giữ nguyên để xử lý riêng. Các đoạn đã lưu trước đó vẫn độc lập.
- Khi dừng, tự nối các đoạn bằng FFmpeg stream copy, không mã hóa lại hình/tiếng. Cần thêm dung lượng tương đương video đang ghép và 1 GB dự trữ; nếu ghép lỗi, giữ các đoạn để phục hồi và thử lại. Các phiên mới tự ghép lại khi phục hồi. Phiên của bản cũ vẫn giữ cơ chế phục hồi cũ.
- Chưa xác nhận ổn định 4–6 giờ. Có bài thử phần cứng rút ngắn chu kỳ để kiểm tra chuyển đoạn thực tế; cần soak test trên máy đích trước phiên quan trọng.

```powershell
cargo test --locked
# Thu hai màn hình và tiếng máy trong 34 giây, dùng đoạn 15 giây để kiểm tra:
cargo test rotates_real_recordings_and_recovers_a_finalized_segment -- --ignored --nocapture
# Thử ghi 4 giờ thật, các đoạn dài 15 phút (chạy thủ công):
.\scripts\soak-test.ps1 -Hours 4 -SegmentMinutes 15
```

## Cấu trúc

- `src/long_session.rs`: điều phối đoạn, giới hạn backlog, giám sát tài nguyên.
- `src/journal.rs`: nhật ký, khóa phiên, phục hồi và power request.
- `src/transcribe.rs`: xử lý Whisper theo đoạn, lưu tiến độ và xuất SRT theo timeline.
- `src/main.rs`: giao diện và trạng thái ứng dụng.
- `src/recorder.rs`: worker, vòng đời capture và hoàn tất encoder.
- `src/audio.rs`: danh sách thiết bị, thu WASAPI, WAV và ghép tiếng vào MP4 bằng FFmpeg.
- `src/preview.rs`: capture xem trước, thu nhỏ ảnh và gửi qua kênh có giới hạn bộ đệm.
- `Cargo.lock`: khóa phiên bản thư viện để build nhất quán.

Backend dùng [windows-capture](https://github.com/NiiightmareXD/windows-capture), Windows Graphics Capture và encoder của Windows. Giao diện dùng [egui/eframe](https://github.com/emilk/egui). Đây là bản nền mới, chưa chuyển các chức năng karaoke hoặc chỉnh sửa video.

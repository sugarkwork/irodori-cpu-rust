# Windows x64: GPUバックエンド

通常のCPU版は `--device cpu`（省略可）。GPU版を使うときだけ、別途 [speech.cpp v0.18.0 Windows x64 Vulkan版](https://github.com/nyosegawa/speech.cpp/releases/tag/v0.18.0) と Vulkan 対応ドライバーが必要です。モデルは CPU と同じローカル GGUF を指定できます。GPU版は `speech.exe` の子プロセスで動作し、CPUの推論カーネルをGPUに移植したものではありません。Vulkanが使えない場合はエラーとなり、CPUへ黙って切り替えません。

```powershell
.\irodori-cpu-rust.exe worker .\model.gguf --device vulkan --speech-exe .\speech-backend\speech.exe --voice-file .\npc.voice.gguf
.\irodori-cpu-rust.exe say .\model.gguf --device vulkan --speech-exe .\speech-backend\speech.exe --steps 4 --text '<whisper>ここだけの話だよ。</whisper>' -o .\out.wav
```

`--vulkan-device Vulkan0` は speech.cpp から見たデバイス名。WindowsのGPU番号・NVMLのGPU番号と一致するとは限りません。複数GPUでは speech.cpp の `devices` コマンドと実測で確認してください。`--precision` はCPUの計算モードです。GPUで使う重みの量子化形式はGGUFで決まります。

`--vulkan-no-warmup` で起動時のウォームアップを省略できます。ただし初回の発話処理や、初めて使う音声長で秒単位の待ちが発生しうるため、`ready` だけで低遅延とは判断しないでください。

ゲームではロード時に一度だけワーカーを起動し、`ready` 後に発話を送ります。WAV生成にゲームのメインスレッドを使わず、失敗時は字幕または用意した音声にフォールバックさせてください。GPUを使う場合は、ゲームやNPCのLLMと同時に動かしたときのVRAMと描画遅延を別途測定してください。

同梱されるのはこのプロジェクトのソースまたは実行ファイルとライセンス通知です。speech.cpp、GGUF、参照音声は同梱しません。別途配布する場合は、それぞれのライセンスと声の権利をご確認ください。

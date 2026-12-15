# irodori-cpu-rust

Irodori-TTS v5で日本語音声をローカル合成するWindows x64向けのCLI・JSON Linesワーカーです。CPU単体で動き、Vulkan GPUも選べます。WAVの作成や、ゲーム・アプリから別プロセスで呼び出す用途に使えます。

## ベースにしたコード

[nyosegawa/irodori-cpu](https://github.com/nyosegawa/irodori-cpu) の **`main` 系統のタグ [v0.1.4](https://github.com/nyosegawa/irodori-cpu/tree/v0.1.4)**（[コミット 71de1d5](https://github.com/nyosegawa/irodori-cpu/commit/71de1d582d8af0091d6e63e8b78541ac7d84e7ee)）を基準にした移植です。上流のC++推論コアをWindows向けに静的リンクし、CLI、ワーカー、WAV出力、主要なSIMDカーネルをRustで実装しています。推論コア全体をRustで書き直したものではありません。

## 動作要件

| 項目 | 要件 |
|---|---|
| OS | Windows x64。Windows 11で検証 |
| CPU | GPU不要。INT8高速経路にはAVX2とFMAを推奨。非対応の演算は従来経路に切り替わります |
| モデル | Irodori-TTS v5互換GGUF。検証済みは [v5-Small-MF Q8_0](https://huggingface.co/sakasegawa/Irodori-TTS-v5-Small-MF-GGUF/blob/6b7f6db8ff613a2c176af66abca74abef3164246/Irodori-TTS-1.3B-MF-v5-Q8_0.gguf)。別途取得してください |
| Vulkan（任意） | Vulkan対応GPU・ドライバーと [speech.cpp v0.18.0 Windows x64 Vulkan版](https://github.com/nyosegawa/speech.cpp/releases/tag/v0.18.0)。 [GPU利用ガイド](WINDOWS-GPU.md) |
| ビルド | Visual Studio 2022「C++によるデスクトップ開発」、CMake 3.20以上、Rust/CargoのWindows MSVCツールチェーン |

合成時にPython、WSL、クラウドAPIは不要です。モデルや参照音声は自動取得しません。

## ビルドと実行

```powershell
.\build.ps1
$model = '.\Irodori-TTS-1.3B-MF-v5-Q8_0.gguf'
$exe = '.\target-static\release\irodori-cpu-rust.exe'
& $exe say $model --device cpu --threads 4 --precision int8 --steps 4 --text '<whisper>ここだけの話だよ。</whisper>' -o .\out.wav
```

MFモデルでは4ステップが標準です。固定の声を使うには、利用許可のある互換の `voice.gguf` を `--voice-file .\npc.voice.gguf` で指定します。WAVは直接渡せません。参照音声の変換は [speech.cppのIrodoriガイド](https://github.com/nyosegawa/speech.cpp/blob/v0.18.0/docs/models/irodori-tts.md) を参照してください。

### ゲームやアプリから利用する

```powershell
& $exe worker $model --device cpu --threads 4 --precision int8
```

標準出力の `ready` を待ち、標準入力にUTF-8のJSONを1行ずつ送ります。標準出力の `chunk` を `seq` 順に連結し、`end` で完了です。PCMはBase64、48 kHz、16-bit little endian、モノラル。参照声を設定した場合は `"voice":"fixed"` を指定します。

```json
{"type":"synthesize","id":"npc-001","voice":"none","steps":4,"seed":314159,"text":"<whisper>ここだけの話だよ。</whisper>"}
```

ワーカーは常駐させてください。CPU版は発話を合成してからPCMを返し、発話途中のキャンセルはできません。合成待ちでゲームのメインスレッドを止めないでください。Vulkanは起動後の初回発話が遅い場合があるため、実際に使う声で事前合成を推奨します。

## CPU最適化と実測

- 入力の最大絶対値・スケール適用・丸めをAVX2化し、INT8への変換を短縮。
- INT8畳み込みで4出力・32要素ずつ計算。時間方向に出力を分け、波形デコーダーの畳み込みとアップサンプルを並列化。
- 起動時のINT8重み準備を並列化。Vulkanはspeech.cppの別プロセスを利用し、CPUカーネルをGPUに移植したものではありません。

Ryzen 7 5800X、Windows 11、4スレッド、MF Q8_0・4ステップ・固定参照声。同じビルドで比較対象の高速化だけを無効化して測定しました。

| 指標 | 高速化なし | 高速化あり |
|---|---:|---:|
| 短文（出力約1.8秒）の初PCM | 3.44秒 | **1.19秒** |
| 長文（出力約5.4〜7.8秒）の初PCM | 19.09秒 | **6.23秒** |
| 短文の波形デコーダー | 2.75秒 | **0.69秒** |
| 起動から受付 | 4.88秒 | **2.03秒** |
| 短文のピーク実RAM | 約2.12 GiB | 約2.12 GiB |

検証した日本語の短文・長文では、最適化の有無でPCMが一致しました。RTX 5060 TiではVulkanの温間初PCMが49〜53 ms、追加VRAMは約1.88 GiBでした。起動直後やゲーム描画と同時実行した値ではありません。再現手順と詳細は [BENCHMARK.md](BENCHMARK.md) を参照してください。

### 長めの発話でデコーダーのメモリを節約（CPU INT8）

Windows x64 の CPU INT8 デコーダーでは、4 スレッドで適格な長さの発話を生成する場合、デコーダー後段を時間方向に分割します。前後に必要な範囲も計算し、重複を捨てるため、区間を単純につないだりクロスフェードを入れたりする処理ではありません。短すぎる入力（32 潜在フレーム未満）、INT8 以外、Vulkan は従来どおりです。環境変数 `IRODORI_CODEC_HALO=0` で無効化でき、`1` を指定すれば他のスレッド数でも対象の CPU INT8 処理に適用できます。モデルや参照音声ファイルの変更は不要です。

```powershell
Remove-Item Env:IRODORI_CODEC_HALO -ErrorAction SilentlyContinue
& $exe worker $model --device cpu --threads 4 --precision int8 --voice-file .\npc.voice.gguf
```

Windows 11・Ryzen 7 5800X・4 スレッド・MF Q8_0・4 ステップの実測では、6.08〜8.64 秒の音声生成で、ピークのプロセス常駐メモリは約 2,674 MiB から約 2,189 MiB、ウォーム時の先頭 PCM 到着中央値は 7.48 秒から 7.22 秒に減りました（同一バイナリの切替比較、各条件のウォーム測定 3 件）。固定シードの PCM は長文 4 件と時間境界の回帰テスト 6 件すべてで一致しました。メモリと速度は音声の長さや実行環境に依存します。

タグ付き日本語の固定声でも確認しました。長さ 0.96／2.8／6.4／12／20 秒を比較し、固定シードで PCM は一致しました。20 秒を含む測定でピーク常駐メモリは約 3,532 MiB から約 2,408 MiB に減りました。短・中の再測定では遅延の悪化は再現されず、12 秒では先頭 PCM の時間はほぼ同じでした。

互換性の確認は `python .\verify_halo.py $exe $model .\npc.voice.gguf` で再現できます。詳しい移植元は [THIRD_PARTY.md](THIRD_PARTY.md) を参照してください。

## ライセンスと謝辞

本リポジトリのコードは [Apache License 2.0](LICENSE)。上流コードのライセンスと改変箇所、依存ライブラリの表記は [THIRD_PARTY.md](THIRD_PARTY.md) にまとめています。**モデル・参照音声・バイナリは同梱していません。** 各モデルの配布条件と参照音声の利用許諾を別途確認してください。

[Irodori-TTS](https://github.com/Aratako/Irodori-TTS) の開発・公開をされた **Aratako** さん、[irodori-cpu](https://github.com/nyosegawa/irodori-cpu) と [speech.cpp](https://github.com/nyosegawa/speech.cpp) の開発・公開をされた **nyosegawa** さん、GGUF変換を公開された [sakasegawa](https://huggingface.co/sakasegawa/Irodori-TTS-v5-Small-MF-GGUF) さんに感謝します。

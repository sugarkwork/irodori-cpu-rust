# 性能と再現方法

Windows 11 x64、AMD Ryzen 7 5800X、INT8計算4スレッド、MF Q8_0 GGUF、4ステップ、seed 314159、固定参照声。通常・囁き・強調をそれぞれ使用。最初のリクエストを除き、短文は6回、長文は3回の中央値。初PCMはリクエスト送信から最初のJSONL音声チャンクまでで、実際の再生開始ではありません。

| CPU波形デコーダーの処理 | 高速化なし | 高速化あり |
|---|---:|---:|
| 入力のINT8変換 | 904 ms | 21 ms |
| 畳み込み／アップサンプル | 1,633 ms | 441 ms |
| Snake活性化 | 105 ms | 104 ms |
| 全体 | 2,747 ms | 687 ms |

| デコーダー段 | アップサンプル（なし → あり） | 残差ブロック（なし → あり） |
|---|---:|---:|
| 1 | 9.6 → 8.9 ms | 78.8 → 40.3 ms |
| 2 | 26.9 → 12.9 ms | 269.6 → 94.6 ms |
| 3 | 80.6 → 26.4 ms | 971.0 → 262.9 ms |
| 4 | 123.4 → 22.8 ms | 1,090.5 → 197.6 ms |

行ごとの中央値の合計は全体の中央値とは一致しません。バッファ準備や出力処理等もあります。8スレッドでは短文の初PCMが1.04秒でした。検証対象のPCMハッシュは最適化前後で一致しました。

## 手元で測る

READMEの手順でビルドし、モデルと互換の参照声GGUFを用意します。以下はPython 3.11以上で実行します（通常の合成にはPython不要）。

```powershell
$model = (Resolve-Path '.\Irodori-TTS-1.3B-MF-v5-Q8_0.gguf').Path
$voice = (Resolve-Path '.\npc.voice.gguf').Path
$exe = (Resolve-Path '.\target-static\release\irodori-cpu-rust.exe').Path
$env:IRODORI_CODEC_PROFILE = '1'
$env:IRODORI_INT8_OPT = 'off'
$env:IRODORI_PACK_OPT = '0'
python .\bench_worker.py --out baseline --model $model --voice $voice --repeats 2 -- $exe worker $model --threads 4 --precision int8 --voice-file $voice

$env:IRODORI_INT8_OPT = 'fast'
$env:IRODORI_PACK_OPT = '1'
python .\bench_worker.py --out optimized --model $model --voice $voice --repeats 2 -- $exe worker $model --threads 4 --precision int8 --voice-file $voice

Remove-Item Env:IRODORI_CODEC_PROFILE,Env:IRODORI_INT8_OPT,Env:IRODORI_PACK_OPT
```

`summary.json` に速度・メモリ、`results.jsonl` にPCMハッシュ、`stderr.log` に処理内訳が出ます。長いセリフは `bench_worker.py --long` で測れます。デコーダーだけを比較する場合は、両方の起動時に同じ `IRODORI_PACK_OPT` を指定してください。

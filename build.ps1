param([string]$Cargo = 'cargo')
$ErrorActionPreference = 'Stop'
Push-Location -LiteralPath $PSScriptRoot
try {
  cmake -S . -B native-static -G 'Visual Studio 17 2022' -A x64 -DIRODORI_STATIC_CRT=ON
  if ($LASTEXITCODE) { throw "CMake configure failed: $LASTEXITCODE" }
  cmake --build native-static --config Release --parallel
  if ($LASTEXITCODE) { throw "Native build failed: $LASTEXITCODE" }
  $env:IRODORI_NATIVE_DIR = Join-Path $PSScriptRoot 'native-static\Release'
  $env:RUSTFLAGS = '-C target-feature=+crt-static'
  & $Cargo build --locked --release --target-dir target-static
  if ($LASTEXITCODE) { throw "Cargo build failed: $LASTEXITCODE" }
  & $Cargo test --locked --release --target-dir target-static
  if ($LASTEXITCODE) { throw "Cargo test failed: $LASTEXITCODE" }
} finally {
  Pop-Location
}

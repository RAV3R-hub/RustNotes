# Cria o instalador, o executavel portatil e as somas SHA-256.
# Nao instala nada: o NSIS oficial, em .zip, fica em target\ferramentas.
param([string]$Destino)
$ErrorActionPreference = 'Stop'
$ProgressPreference = 'SilentlyContinue'
$raiz = Split-Path $PSScriptRoot
if (-not $Destino) { $Destino = Join-Path $raiz 'target\publicar' }
$Destino = [IO.Path]::GetFullPath($Destino)
if ((Test-Path $Destino) -and (Get-ChildItem $Destino)) { throw "$Destino nao esta vazia" }
$null = New-Item -ItemType Directory -Force $Destino

$nsis = '3.13'
$soma = 'ba63dffc4410ee89193e1cb5a41989991bd77c61068da17e3156d136b7b0b3d8'
$ferramentas = Join-Path $raiz 'target\ferramentas'
$zip = Join-Path $ferramentas "nsis-$nsis.zip"
$null = New-Item -ItemType Directory -Force $ferramentas
if (-not (Test-Path $zip)) {
  & curl.exe -sSfL --retry 4 -o $zip "https://downloads.sourceforge.net/project/nsis/NSIS%203/$nsis/nsis-$nsis.zip"
  if ($LASTEXITCODE) { throw 'o NSIS nao foi baixado' }
}
if ((Get-FileHash $zip -Algorithm SHA256).Hash -ne $soma) { throw "$zip nao e o arquivo oficial" }
if (-not (Test-Path "$ferramentas\nsis-$nsis\makensis.exe")) { Expand-Archive $zip $ferramentas }

# Sem isto, o executavel guarda o caminho das pastas, com o nome de quem compilou. O cargo soma
# estas opcoes as de .cargo\config.toml.
$casa = if ($env:CARGO_HOME) { $env:CARGO_HOME } else { Join-Path $env:USERPROFILE '.cargo' }
$config = Join-Path $ferramentas 'caminhos.toml'
[IO.File]::WriteAllText($config, "[target.x86_64-pc-windows-msvc]`nrustflags = ['--remap-path-prefix=$raiz=RustNotes', '--remap-path-prefix=$casa=cargo']`n")
Push-Location $raiz
& cargo build --config $config --release --locked --manifest-path "$raiz\Cargo.toml" -p rustnotes
$falhou = $LASTEXITCODE
Pop-Location
if ($falhou) { throw 'a compilacao falhou' }
$programa = Join-Path $raiz 'target\release\rustnotes.exe'
$versao = [regex]::Match([IO.File]::ReadAllText("$raiz\crates\app\Cargo.toml"), '(?m)^version = "(\d+\.\d+\.\d+)"').Groups[1].Value
if (-not $versao) { throw 'versao nao encontrada' }
$bytes = [Text.Encoding]::GetEncoding(28591).GetString([IO.File]::ReadAllBytes($programa))
foreach ($p in $env:USERPROFILE, $raiz) {
  if ($bytes.IndexOf($p, [StringComparison]::OrdinalIgnoreCase) -ge 0) { throw "o executavel guarda o caminho $p" }
}
if ($bytes -match 'VCRUNTIME140') { throw 'o executavel depende do Visual C++' }

$licencas = Join-Path $Destino 'licencas-de-terceiros.txt'
& "$PSScriptRoot\licencas.ps1" -Saida $licencas
$instalador = Join-Path $Destino "RustNotes-$versao-instalador.exe"
& "$ferramentas\nsis-$nsis\makensis.exe" -V3 -WX -INPUTCHARSET UTF8 "-DVERSAO=$versao" "-DPROGRAMA=$programa" "-DLICENCAS=$licencas" "-DSAIDA=$instalador" "$PSScriptRoot\rustnotes.nsi"
if ($LASTEXITCODE) { throw 'o makensis falhou' }
Copy-Item $programa (Join-Path $Destino "RustNotes-$versao-portatil.exe")
Copy-Item (Join-Path $raiz 'LICENSE') (Join-Path $Destino 'LICENSE.txt')

$somas = Get-ChildItem $Destino -File | Sort-Object Name | ForEach-Object { "$((Get-FileHash $_.FullName -Algorithm SHA256).Hash.ToLower()) *$($_.Name)" }
[IO.File]::WriteAllText((Join-Path $Destino 'SHA256SUMS.txt'), ($somas -join "`n") + "`n")
$somas

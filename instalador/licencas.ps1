# Junta os avisos de licenca das bibliotecas que entram no executavel.
param([Parameter(Mandatory)][string]$Saida, [string]$Resumo)
$ErrorActionPreference = 'Stop'
[Console]::OutputEncoding = [Text.Encoding]::UTF8
$raiz = Split-Path $PSScriptRoot
$casa = if ($env:CARGO_HOME) { $env:CARGO_HOME } else { Join-Path $env:USERPROFILE '.cargo' }
$fontes = Get-ChildItem (Join-Path $casa 'registry\src') -Directory | ForEach-Object FullName
$linhas = & cargo tree --manifest-path "$raiz\Cargo.toml" -p rustnotes -e normal --locked --target x86_64-pc-windows-msvc --prefix none --format '{p}|{l}|{r}'
if ($LASTEXITCODE) { throw 'cargo tree falhou' }
$pacotes = $linhas | ForEach-Object { $_ -replace ' \(\*\)$', '' } | Where-Object { $_ -notmatch '^rustnotes' } | Sort-Object -Unique
$texto = New-Object Text.StringBuilder
$null = $texto.AppendLine("RustNotes: licencas de terceiros`r`n`r`nBiblioteca padrao do Rust: MIT OR Apache-2.0, https://www.rust-lang.org/policies/licenses`r`n")
$tabela = @(); $sem = @(); $apache = ''
foreach ($l in $pacotes) {
  $p, $licenca, $origem = $l -split '\|'
  $nome, $versao = ($p -split ' ')[0, 1]
  $versao = $versao.TrimStart('v')
  if (-not $licenca) { throw "$nome nao declara a licenca" }
  $pasta = $fontes | ForEach-Object { Join-Path $_ "$nome-$versao" } | Where-Object { Test-Path $_ } | Select-Object -First 1
  if (-not $pasta) { throw "$nome $versao nao esta em $casa" }
  $avisos = @(Get-ChildItem $pasta -Recurse -File | Where-Object { $_.Name -match '^(LICEN[CS]E|COPYING|NOTICE|COPYRIGHT|UNLICENSE|OFL|UFL)' -and $_.Extension -notin '.rs', '.toml' } | Sort-Object FullName)
  $null = $texto.AppendLine(('=' * 78) + "`r`n$nome $versao`r`n$licenca`r`n$origem`r`n")
  if (-not $avisos) {
    # A BSL-1.0 dispensa o aviso em executaveis. Outra licenca sem texto precisa de atencao.
    if ($licenca -match 'Apache-2\.0') { $null = $texto.AppendLine("Usado sob a Apache-2.0. O texto esta no fim deste arquivo.`r`n") }
    elseif ($licenca -ne 'BSL-1.0') { throw "$nome $versao nao traz o texto da licenca $licenca" }
    $sem += "$nome $versao ($licenca)"
  }
  foreach ($a in $avisos) {
    $aviso = [IO.File]::ReadAllText($a.FullName).Trim()
    $null = $texto.AppendLine("--- $($a.Name)`r`n`r`n$aviso`r`n")
    if (-not $apache -and $aviso -match '^\s*Apache License\s+Version 2\.0' -and $aviso -match 'END OF TERMS AND CONDITIONS') { $apache = $aviso }
  }
  $tabela += [pscustomobject]@{ Nome = $nome; Versao = $versao; Licenca = $licenca }
}
if (-not $apache) { throw 'falta o texto da Apache-2.0' }
$null = $texto.AppendLine(('=' * 78) + "`r`nApache-2.0`r`n`r`n$apache")
[IO.File]::WriteAllText($Saida, $texto.ToString(), (New-Object Text.UTF8Encoding $true))
if ($Resumo) { $tabela | Export-Csv $Resumo -NoTypeInformation -Encoding UTF8 }
"$($tabela.Count) bibliotecas; sem arquivo de licenca no pacote: $($sem.Count)"
$sem | ForEach-Object { "  $_" }

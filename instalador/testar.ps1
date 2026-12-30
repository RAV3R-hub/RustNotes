# Instala e desinstala de verdade. So roda nas maquinas descartaveis do GitHub.
# Com -Anterior, tambem atualiza a partir da versao ja publicada.
param([Parameter(Mandatory)][string]$Instalador, [string]$Anterior)
$ErrorActionPreference = 'Stop'
if ($env:GITHUB_ACTIONS -ne 'true' -or $env:RUNNER_ENVIRONMENT -ne 'github-hosted') { throw 'Este teste altera o Windows: use so no GitHub Actions.' }

$pasta = "$env:LOCALAPPDATA\Programs\RustNotes"
$programa = "$pasta\rustnotes.exe"
$atalho = "$env:APPDATA\Microsoft\Windows\Start Menu\Programs\RustNotes.lnk"
$remover = 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall\RustNotes'
$abrirCom = 'HKCU:\Software\Classes\Applications\rustnotes.exe'
$dados = "$env:APPDATA\RustNotes"

function Conferir([bool]$ok, [string]$oque) { if (-not $ok) { throw "FALHOU: $oque" }; "ok: $oque" }
function Executar([string]$arquivo) { (Start-Process $arquivo '/S' -Wait -PassThru).ExitCode }
function Desinstalar {
  $null = Executar "$pasta\desinstalar.exe"
  # O desinstalador continua em uma copia temporaria.
  $t = [Diagnostics.Stopwatch]::StartNew()
  while ((Test-Path $remover) -and $t.Elapsed.TotalSeconds -lt 60) { Start-Sleep -Milliseconds 200 }
  Start-Sleep 1
}
function Padroes { foreach ($e in '.log', '.txt') { (cmd /c "assoc $e 2>nul") + '|' + (Get-ItemProperty "HKCU:\Software\Classes\$e" -ErrorAction SilentlyContinue).'(default)' } }

$antes = (Padroes) -join ';'
Conferir ((Executar $Instalador) -eq 0) 'instala sem perguntas'
Conferir (Test-Path $programa) 'o programa esta na pasta do usuario'
Conferir (Test-Path "$pasta\LICENSE.txt") 'a licenca vai junto'
Conferir (Test-Path $atalho) 'ha um atalho no menu Iniciar'
Conferir ((Get-ItemProperty $remover).InstallLocation -eq $pasta) 'aparece em Aplicativos instalados'
Conferir (-not (Test-Path $abrirCom)) 'Abrir com comeca desmarcado'
Conferir (((Padroes) -join ';') -eq $antes) 'os programas padrao nao mudaram'

$aberto = [IO.File]::Open($programa, 'Open', 'Read', 'Read')
Conferir ((Executar $Instalador) -ne 0) 'nao troca o programa em uso'
$null = Executar "$pasta\desinstalar.exe"; Start-Sleep 5
Conferir ((Test-Path $programa) -and (Test-Path $remover)) 'nao remove o programa em uso'
$aberto.Close()

$p = Start-Process $programa '--grafico=cpu' -PassThru
Start-Sleep 5
Conferir (-not $p.HasExited) 'o programa instalado abre'
$null = $p.CloseMainWindow()
if (-not $p.WaitForExit(10000)) { $p.Kill(); throw 'FALHOU: o programa nao fechou' }

$null = New-Item -ItemType Directory -Force $dados
Set-Content "$dados\favoritos.json" '{}'
Set-Content "$pasta\meu.txt" 'inventado'
# Como o Windows faz quando alguem usa o Abrir com em outra copia do programa.
$null = New-Item -Force "$abrirCom\shell\open\command" -Value '"C:\outra\rustnotes.exe" "%1"'
Conferir ((Executar $Instalador) -eq 0) 'instala por cima'
Desinstalar
Conferir (-not (Test-Path $programa)) 'remove o programa'
Conferir (-not (Test-Path "$pasta\LICENSE.txt")) 'remove a licenca'
Conferir (-not (Test-Path $atalho)) 'remove o atalho'
Conferir (-not (Test-Path $remover)) 'sai de Aplicativos instalados'
Conferir (Test-Path "$dados\favoritos.json") 'mantem os favoritos'
Conferir (Test-Path "$pasta\meu.txt") 'mantem arquivos de outra origem'
Conferir (Test-Path $abrirCom) 'mantem o Abrir com que nao e do instalador'

if ($Anterior) {
  function Versao { (Get-ItemProperty $remover).DisplayVersion }
  $nova = [regex]::Match($Instalador, 'RustNotes-(\d+\.\d+\.\d+)-').Groups[1].Value
  $velha = [regex]::Match($Anterior, 'RustNotes-(\d+\.\d+\.\d+)-').Groups[1].Value
  $lista = '{"versao":1,"categorias":[{"id":"a","nome":"Lojas","recolhida":false},{"id":"b","nome":"Sul","dentro_de":"a","recolhida":false},{"id":"c","nome":"Caixas","dentro_de":"b","recolhida":false}],"favoritos":[{"id":"f","categoria":"c","nome":"Pedidos","pasta":"C:\\inventada","modelo":"pedidos.log"}]}'
  [IO.File]::WriteAllText("$dados\favoritos.json", $lista)
  [IO.File]::WriteAllText("$dados\janela.json", '{"tema":"escuro","favoritos_abertos":true}')
  Conferir ((Executar $Anterior) -eq 0) "instala a $velha"
  Conferir ((Versao) -eq $velha) "a $velha aparece em Aplicativos instalados"
  Conferir ((Executar $Instalador) -eq 0) "atualiza da $velha para a $nova"
  Conferir ((Versao) -eq $nova) "a $nova aparece em Aplicativos instalados"
  $p = Start-Process $programa '--grafico=cpu' -PassThru
  Start-Sleep 5
  Conferir (-not $p.HasExited) 'o programa atualizado abre'
  $null = $p.CloseMainWindow()
  if (-not $p.WaitForExit(10000)) { $p.Kill(); throw 'FALHOU: o programa atualizado nao fechou' }
  Conferir ([IO.File]::ReadAllText("$dados\favoritos.json") -eq $lista) 'os favoritos nao mudaram'
  Conferir (-not (Get-ChildItem "$dados\favoritos-danificado-*")) 'a lista foi aceita'
  Desinstalar
  Conferir (-not (Test-Path $programa)) 'remove a versao atualizada'
}

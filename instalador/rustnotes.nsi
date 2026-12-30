; Instala só para o usuário atual, sem pedir administrador.
; Compile com instalador\criar.ps1, que passa VERSAO, PROGRAMA, LICENCAS e SAIDA.

Unicode true
RequestExecutionLevel user
ManifestDPIAware true
SetCompressor /SOLID lzma
!include MUI2.nsh
!include LogicLib.nsh
!include Sections.nsh
!include WinVer.nsh
!include x64.nsh

!define ICONE "..\arte\icone.ico"
!define REMOVER "Software\Microsoft\Windows\CurrentVersion\Uninstall\RustNotes"
!define ABRIR_COM "Software\Classes\Applications\rustnotes.exe"
!define ENDERECO "https://github.com/RAV3R-hub/RustNotes"

Name "RustNotes"
OutFile "${SAIDA}"
InstallDir "$LOCALAPPDATA\Programs\RustNotes"
InstallDirRegKey HKCU "${REMOVER}" "InstallLocation"
BrandingText "RustNotes ${VERSAO}"

VIProductVersion "${VERSAO}.0"
VIAddVersionKey /LANG=1046 "ProductName" "RustNotes"
VIAddVersionKey /LANG=1046 "FileDescription" "Instalador do RustNotes"
VIAddVersionKey /LANG=1046 "FileVersion" "${VERSAO}"
VIAddVersionKey /LANG=1046 "ProductVersion" "${VERSAO}"
VIAddVersionKey /LANG=1046 "LegalCopyright" ""

!define MUI_ICON "${ICONE}"
!define MUI_UNICON "${ICONE}"
!define MUI_ABORTWARNING
!define MUI_COMPONENTSPAGE_SMALLDESC
!define MUI_FINISHPAGE_RUN "$INSTDIR\rustnotes.exe"
!define MUI_FINISHPAGE_RUN_TEXT "Abrir o RustNotes"
!insertmacro MUI_PAGE_COMPONENTS
!insertmacro MUI_PAGE_DIRECTORY
!insertmacro MUI_PAGE_INSTFILES
!insertmacro MUI_PAGE_FINISH
!insertmacro MUI_UNPAGE_CONFIRM
!insertmacro MUI_UNPAGE_COMPONENTS
!insertmacro MUI_UNPAGE_INSTFILES
!insertmacro MUI_LANGUAGE "PortugueseBR"

; Nunca encerra o programa: pode haver alterações não salvas.
!macro ESPERAR_FECHAR
  ${Do}
    ${IfNot} ${FileExists} "$INSTDIR\rustnotes.exe"
      ${Break}
    ${EndIf}
    ClearErrors
    FileOpen $0 "$INSTDIR\rustnotes.exe" a
    ${IfNot} ${Errors}
      FileClose $0
      ${Break}
    ${EndIf}
    MessageBox MB_RETRYCANCEL|MB_ICONEXCLAMATION "O RustNotes está aberto. Salve o que precisar, feche todas as janelas dele e tente de novo." /SD IDCANCEL IDRETRY +3
    SetErrorLevel 2
    Abort "O RustNotes está aberto. Nada foi alterado."
  ${Loop}
!macroend

!macro AVISAR_O_WINDOWS
  System::Call 'shell32::SHChangeNotify(i 0x08000000, i 0, p 0, p 0)'
!macroend

Section "RustNotes" PROGRAMA_
  SectionIn RO
  !insertmacro ESPERAR_FECHAR
  SetOutPath "$INSTDIR"
  ClearErrors
  File "/oname=rustnotes.exe" "${PROGRAMA}"
  File "/oname=LICENSE.txt" "..\LICENSE"
  File "/oname=licencas-de-terceiros.txt" "${LICENCAS}"
  WriteUninstaller "$INSTDIR\desinstalar.exe"
  ${If} ${Errors}
    MessageBox MB_OK|MB_ICONSTOP "Não foi possível gravar em $INSTDIR. Escolha outra pasta." /SD IDOK
    SetErrorLevel 2
    Abort "Não foi possível gravar em $INSTDIR."
  ${EndIf}
  WriteRegStr HKCU "${REMOVER}" "DisplayName" "RustNotes"
  WriteRegStr HKCU "${REMOVER}" "DisplayVersion" "${VERSAO}"
  WriteRegStr HKCU "${REMOVER}" "DisplayIcon" "$INSTDIR\rustnotes.exe"
  WriteRegStr HKCU "${REMOVER}" "Publisher" "RustNotes"
  WriteRegStr HKCU "${REMOVER}" "URLInfoAbout" "${ENDERECO}"
  WriteRegStr HKCU "${REMOVER}" "InstallLocation" "$INSTDIR"
  WriteRegStr HKCU "${REMOVER}" "UninstallString" '"$INSTDIR\desinstalar.exe"'
  WriteRegStr HKCU "${REMOVER}" "QuietUninstallString" '"$INSTDIR\desinstalar.exe" /S'
  WriteRegDWORD HKCU "${REMOVER}" "NoModify" 1
  WriteRegDWORD HKCU "${REMOVER}" "NoRepair" 1
  SectionGetSize ${PROGRAMA_} $0
  WriteRegDWORD HKCU "${REMOVER}" "EstimatedSize" $0
SectionEnd

Section "Atalho no menu Iniciar" ATALHO_
  CreateShortcut "$SMPROGRAMS\RustNotes.lnk" "$INSTDIR\rustnotes.exe"
  WriteRegDWORD HKCU "${REMOVER}" "Atalho" 1
SectionEnd

; Só põe o RustNotes na lista do "Abrir com". O programa padrão de cada tipo não muda.
Section /o "Aparecer em $\"Abrir com$\"" ABRIR_COM_
  WriteRegStr HKCU "${ABRIR_COM}" "FriendlyAppName" "RustNotes"
  WriteRegStr HKCU "${ABRIR_COM}\shell\open\command" "" '"$INSTDIR\rustnotes.exe" "%1"'
  WriteRegStr HKCU "${ABRIR_COM}\SupportedTypes" ".log" ""
  WriteRegStr HKCU "${ABRIR_COM}\SupportedTypes" ".txt" ""
  WriteRegStr HKCU "${ABRIR_COM}\SupportedTypes" ".out" ""
  WriteRegStr HKCU "${ABRIR_COM}\SupportedTypes" ".gz" ""
  WriteRegStr HKCU "${ABRIR_COM}\SupportedTypes" ".tgz" ""
  WriteRegStr HKCU "${ABRIR_COM}\SupportedTypes" ".tar" ""
  WriteRegStr HKCU "${ABRIR_COM}\SupportedTypes" ".zip" ""
  WriteRegStr HKCU "${ABRIR_COM}\SupportedTypes" ".7z" ""
  WriteRegDWORD HKCU "${REMOVER}" "AbrirCom" 1
  !insertmacro AVISAR_O_WINDOWS
SectionEnd

LangString SOBRE_PROGRAMA 1046 "O programa, a licença dele e as das bibliotecas que ele usa."
LangString SOBRE_ATALHO 1046 "Põe o RustNotes no menu Iniciar."
LangString SOBRE_ABRIR_COM 1046 "Põe o RustNotes na lista do Abrir com, para logs, textos e pacotes. O programa padrão não muda."
LangString SOBRE_REMOVER 1046 "Remove o programa e os atalhos."
LangString SOBRE_DADOS 1046 "Apaga os favoritos, o tema e as outras escolhas. Não há como desfazer. Nenhum log é apagado."

!insertmacro MUI_FUNCTION_DESCRIPTION_BEGIN
  !insertmacro MUI_DESCRIPTION_TEXT ${PROGRAMA_} $(SOBRE_PROGRAMA)
  !insertmacro MUI_DESCRIPTION_TEXT ${ATALHO_} $(SOBRE_ATALHO)
  !insertmacro MUI_DESCRIPTION_TEXT ${ABRIR_COM_} $(SOBRE_ABRIR_COM)
!insertmacro MUI_FUNCTION_DESCRIPTION_END

Function .onInit
  ${IfNot} ${RunningX64}
  ${OrIfNot} ${AtLeastWin10}
    MessageBox MB_OK|MB_ICONSTOP "O RustNotes precisa do Windows 10 ou mais novo, de 64 bits." /SD IDOK
    SetErrorLevel 2
    Abort
  ${EndIf}
  ; Uma versão nova mantém a escolha da anterior.
  ReadRegStr $0 HKCU "${ABRIR_COM}" "FriendlyAppName"
  ${If} $0 == "RustNotes"
    !insertmacro SelectSection ${ABRIR_COM_}
  ${EndIf}
FunctionEnd

Section "un.RustNotes" REMOVER_
  SectionIn RO
  !insertmacro ESPERAR_FECHAR
  ; Só o que este instalador criou: a pasta pode ter outros arquivos.
  Delete "$INSTDIR\rustnotes.exe"
  Delete "$INSTDIR\LICENSE.txt"
  Delete "$INSTDIR\licencas-de-terceiros.txt"
  Delete "$INSTDIR\desinstalar.exe"
  RMDir "$INSTDIR"
  ; Se o RustNotes foi instalado de novo em outra pasta, o resto é daquela instalação.
  ReadRegStr $0 HKCU "${REMOVER}" "InstallLocation"
  ${If} $0 == $INSTDIR
    ; O Windows cria uma entrada igual a esta quando alguém usa o "Abrir com" em outra cópia.
    ReadRegDWORD $0 HKCU "${REMOVER}" "AbrirCom"
    ${If} $0 == 1
      DeleteRegKey HKCU "${ABRIR_COM}"
    ${EndIf}
    ReadRegDWORD $0 HKCU "${REMOVER}" "Atalho"
    ${If} $0 == 1
      Delete "$SMPROGRAMS\RustNotes.lnk"
    ${EndIf}
    DeleteRegKey HKCU "${REMOVER}"
    !insertmacro AVISAR_O_WINDOWS
  ${EndIf}
SectionEnd

; Desmarcada: sem alguém pedir, os favoritos ficam.
Section /o "un.Apagar favoritos e configurações" DADOS_
  Delete "$APPDATA\RustNotes\favoritos.json"
  Delete "$APPDATA\RustNotes\favoritos.anterior.json"
  Delete "$APPDATA\RustNotes\favoritos.trava"
  Delete "$APPDATA\RustNotes\favoritos-danificado-*.json"
  Delete "$APPDATA\RustNotes\favoritos-*.novo"
  Delete "$APPDATA\RustNotes\janela.json"
  Delete "$APPDATA\RustNotes\janela-*.novo"
  RMDir "$APPDATA\RustNotes"
SectionEnd

!insertmacro MUI_UNFUNCTION_DESCRIPTION_BEGIN
  !insertmacro MUI_DESCRIPTION_TEXT ${REMOVER_} $(SOBRE_REMOVER)
  !insertmacro MUI_DESCRIPTION_TEXT ${DADOS_} $(SOBRE_DADOS)
!insertmacro MUI_UNFUNCTION_DESCRIPTION_END

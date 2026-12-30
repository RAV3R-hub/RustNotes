# Distribuição

## Ferramenta do instalador

Pesquisado em 2026-12-30:

| Opção | A favor | Contra |
|---|---|---|
| **[NSIS](https://nsis.sourceforge.io/Download) 3.13 (escolhida)** | Licença livre (zlib). Há um `.zip` oficial que funciona sem instalar. Um executável só | A linguagem dos scripts é antiga |
| [Inno Setup](https://jrsoftware.org/isdl.php) 7.1.1 | Scripts mais simples | Pede a compra de uma licença para uso comercial. O download oficial é um instalador |
| [WiX](https://docs.firegiant.com/wix/osmf/) 7 | Cria `.msi`, bom para empresas | Taxa de manutenção para quem ganha dinheiro com ele, e mais trabalho para instalar sem administrador |

O instalador funciona por usuário, em `%LOCALAPPDATA%\Programs\RustNotes`. Ele nunca encerra o programa, porque pode haver alterações não salvas: pede para fechar. A desinstalação apaga só o que o instalador criou.

## Criar os arquivos

```powershell
powershell -ExecutionPolicy Bypass -File instalador\criar.ps1
```

O resultado fica em `target\publicar`: o instalador, o portátil, a licença do RustNotes, as de terceiros e `SHA256SUMS.txt`. O NSIS é baixado para `target\ferramentas` e só é usado se a soma SHA-256 for a do arquivo oficial. Nada é instalado.

## Publicar uma versão

O fluxo `publicar.yml` roda os testes, cria os arquivos e testa a instalação, a atualização a partir da última versão publicada e a remoção em uma máquina descartável do GitHub.

1. Usar **Actions → Publicar → Run workflow** para ver se tudo passa, sem publicar.
2. Mudar a versão em `crates/app/Cargo.toml` e enviar uma tag igual, como `v0.2.0`.
3. Revisar o rascunho que aparece em **Releases** e publicar.

Publique só os arquivos criados pelo GitHub.

## Assinatura

A licença não muda os avisos do Windows: eles dependem da assinatura digital e da reputação do arquivo. Sem assinatura, [o SmartScreen avisa, e a reputação recomeça a cada versão](https://learn.microsoft.com/windows/apps/package-and-deploy/smartscreen-reputation). Assinar com um certificado confiável deixa a reputação passar de uma versão para a outra, mas não evita o aviso no começo. O Controle Inteligente de Aplicativos do Windows 11 pode bloquear o que não é assinado.

## Licenças

O RustNotes usa a licença MIT. O texto está em [LICENSE](../LICENSE) e vai com o instalador e ao lado do portátil, como `LICENSE.txt`.

O executável usa 146 bibliotecas, contando as que só ajudam a compilar parte do código. Pelo que cada uma declara:

| Licença | Bibliotecas | O que pede |
|---|---|---|
| MIT ou Apache-2.0, à escolha, às vezes com outras opções | cerca de 110 | Incluir o aviso |
| Só MIT, só Apache-2.0, ISC, Zlib ou BSD | cerca de 20 | Incluir o aviso |
| Unicode-3.0 | 4, e parte de outras 2 | Incluir o aviso |
| BSL-1.0 | 2 | Nada em executáveis |
| bzip2-1.0.6 | 1 | Não dizer que o código original é seu |
| OFL-1.1 e Ubuntu-font-1.0 | letras de `epaint_default_fonts` | Incluir o aviso; não vender as letras sozinhas |
| CC0-1.0 ou MIT-0, Unlicense ou MIT | 6 | Nada, ou incluir o aviso |

- Nenhuma obriga a abrir o código do RustNotes nem impede o uso da MIT. A `self_cell` oferece GPL-2.0 ou Apache-2.0, e vale a Apache-2.0.
- Os avisos são reunidos em `licencas-de-terceiros.txt`, que vai com o instalador e fica ao lado do portátil na página da versão.
- 14 pacotes não trazem o texto da licença. Doze aceitam a Apache-2.0, e o texto dela está no fim do arquivo; um só usa a Apache-2.0; o outro é BSL-1.0.
- Isto é um levantamento automático, não uma análise jurídica.

<img src="arte/icone.png" width="72" alt="">

# RustNotes

**Abra, filtre e edite logs de mais de 10 GB no Windows, com pouca memória.**

O RustNotes não carrega o arquivo inteiro na memória: lê do disco só o que precisa para a tela e para a busca em andamento.

É para quem investiga problemas em logs: suporte, desenvolvimento e administração de servidores.

![Um log com o filtro ERROR: só as linhas com erro aparecem, com os números originais, entre a barra de favoritos e a de busca](docs/imagens/filtro.png)

*As imagens usam logs inventados.*

**[Baixar a versão mais recente](https://github.com/RAV3R-hub/RustNotes/releases/latest)**, com instalador ou portátil.

## O que ele faz

**Investigar**

- Mostra o começo do arquivo logo ao abrir e vai ao fim antes de terminar de contar as linhas
- Busca texto ou regex e filtra linhas, mantendo os números originais
- Filtra por período, em logs com data e hora no começo da linha
- Filtra por PID, thread e sessão, em logs do agente PASOE
- Grava as linhas filtradas em um arquivo novo
- Acompanha o log ao vivo e percebe quando ele é trocado ou esvaziado

**Organizar**

- Abre vários arquivos em abas
- Guarda logs favoritos em categorias e subcategorias, em vários níveis, e acha o de hoje pela data no nome
- Tem tema claro e escuro

**Abrir e editar**

- Abre textos dentro de `.gz`, `.zip`, `.tar`, `.tar.gz` e `.7z`, só para leitura
- Reconhece UTF-8, UTF-16 e Windows-1252
- Edita e salva sem carregar o arquivo na memória. Todo arquivo abre só para leitura, até você permitir a edição

![O mesmo log em edição, no tema escuro, com uma anotação e o aviso de alterações não salvas](docs/imagens/edicao.png)

## Quanto usa de memória

Medido com um log inventado de 10 GB (114 milhões de linhas), em um computador com SSD, com uma aba:

| Situação | Memória |
|---|---|
| Aberto, com as linhas contadas | 94 a 148 MB |
| Editando e salvando os 10 GB, no pico | 97 MB |
| O mesmo, com a janela desenhada pela CPU, sem usar a placa de vídeo | 18 MB |

O valor de 148 MB apareceu na primeira abertura de um executável novo; nas seguintes, ficou perto de 95 MB.

A meta é ficar abaixo de 200 MB com uma aba. Filtros, pacotes e várias abas usam mais.

## Baixar

A [versão mais recente](https://github.com/RAV3R-hub/RustNotes/releases/latest) vem de dois jeitos:

| | Instalador | Portátil |
|---|---|---|
| Arquivo | `RustNotes-<versão>-instalador.exe` | `RustNotes-<versão>-portatil.exe` |
| Como usar | Instala para o seu usuário, sem pedir administrador | É só abrir, de qualquer pasta |
| Atalho no menu Iniciar | Sim, se você quiser | Não |
| Para remover | Pelas configurações do Windows | Apague o arquivo |

Os dois são o mesmo programa. Nenhum vira o programa padrão para `.log` ou `.txt`; o instalador pode incluí-lo em **Abrir com**, se você marcar a opção. Os favoritos e o tema ficam em `%APPDATA%\RustNotes` nos dois casos, e a desinstalação só os apaga se você pedir.

### O aviso do Windows

Ao abrir o instalador ou o portátil, o Windows pode dizer que "O Windows protegeu o computador". Isso acontece porque os dois ainda não têm assinatura digital: [o SmartScreen avisa sobre programas sem assinatura e pouco baixados](https://learn.microsoft.com/windows/apps/package-and-deploy/smartscreen-reputation).

1. Baixe só da página de versões deste projeto: <https://github.com/RAV3R-hub/RustNotes/releases/latest>.
2. Antes de abrir, confira a soma SHA-256. No PowerShell, na pasta do download:

   ```powershell
   Get-FileHash .\RustNotes-*.exe -Algorithm SHA256 | Format-List
   ```

3. Compare com a linha do mesmo arquivo em `SHA256SUMS.txt`, na mesma página. Letras maiúsculas ou minúsculas não fazem diferença. Se a soma for outra, não abra o arquivo.
4. Se for a mesma, clique em **Mais informações** e em **Executar assim mesmo**.

Em computadores de empresas, a opção de executar pode estar bloqueada: fale com quem cuida deles. O Controle Inteligente de Aplicativos do Windows 11, quando ligado, também pode bloquear o programa.

### Requisitos

Windows 10 ou mais novo, de 64 bits. Os testes foram no Windows 11 e em um Windows Server; o Windows 10 ainda não foi testado. Não precisa de placa de vídeo nem de outros programas.

## Primeiros passos

1. Arraste um log para a janela.
2. `Ctrl+F` busca, e `Ctrl+Shift+F` filtra as linhas.
3. **Ao vivo** acompanha o que chega.
4. O botão direito na aba guarda o log nos favoritos.
5. Para editar, use **Editar → Permitir edição**.

Todas as funções estão no menu, com os atalhos ao lado. O [manual](docs/uso.md) explica cada uma.

## O que ele não faz

- Não substitui texto nem edita arquivos dentro de pacotes.
- Não abre `.rar` nem pacotes com senha.
- Salvar exige espaço livre para uma cópia inteira do arquivo, mais 1 GB.
- O que não foi salvo se perde se o programa for encerrado à força ou a energia cair.
- Em arquivos da rede, buscar e filtrar podem demorar, porque leem o arquivo inteiro.
- Só existe para Windows e em português.

A lista completa está no [manual](docs/uso.md#limitações).

## Problemas e ideias

Escreva em [Issues](https://github.com/RAV3R-hub/RustNotes/issues). Ajuda dizer a versão, que aparece em **? → Sobre o RustNotes**, o tamanho do arquivo e o que você fez. **Não anexe logs de verdade:** eles podem ter senhas e dados de outras pessoas. Um trecho inventado basta.

## Compilar

Precisa do Windows, do [Rust](https://rustup.rs) e das ferramentas de C++ do Visual Studio, com o SDK do Windows:

```powershell
cargo run --release -p rustnotes
```

O executável fica em `target\release\rustnotes.exe`. Para criar o instalador, veja [docs/distribuicao.md](docs/distribuicao.md).

## Licença

O RustNotes é software livre, sob a licença [MIT](LICENSE): qualquer pessoa pode usar, modificar e distribuir o código, desde que mantenha o aviso de direitos e o texto da licença. As bibliotecas usadas têm licenças próprias, listadas em [docs/distribuicao.md](docs/distribuicao.md#licenças).

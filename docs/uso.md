# Como usar o RustNotes

Use **Arquivo → Abrir…** ou arraste arquivos para a janela. Cada arquivo abre em uma aba. Também dá para passar os arquivos na linha de comando:

```powershell
rustnotes.exe "C:\caminho\do\arquivo.log"
```

Onde não há OpenGL 2.0, como na Área de Trabalho Remota de um servidor, a janela é desenhada pela CPU, e a barra de baixo mostra "CPU". Para forçar um modo, use `--grafico=cpu` ou `--grafico=opengl`.

**Ao vivo.** O modo ao vivo começa desligado, e o arquivo é mostrado como estava ao abrir. Com ele ligado, rolar para cima pausa o acompanhamento, e só o botão **Ao vivo** retoma. Com ele desligado, **Há conteúdo novo** aparece ao lado do botão quando o arquivo cresce: um clique mostra o que chegou sem sair do lugar, e o `F5` também.

**Logs na rede.** O Windows guarda o tamanho de um arquivo da rede enquanto algum programa do seu computador o mantém aberto, e por uns 10 segundos depois. Se o servidor não avisa do que ele mesmo grava, o log parece parado, até no Explorador. Por isso o RustNotes fecha o arquivo depois de 3 segundos sem ler e o abre de novo quando precisa. Nesses servidores, uma linha nova pode levar uns 25 segundos para aparecer, mesmo ao vivo. Logo depois de um `F5`, **Conferindo se há mais…** indica que o resto ainda pode chegar sozinho.

Todas as funções estão no menu, no alto da janela.

| Atalho | Ação |
|---|---|
| `Alt`, ou `Alt` com a letra sublinhada | Ir para o menu. As setas andam por ele, `Enter` escolhe e `Esc` sai |
| `F5` | Ler de novo o arquivo |
| `Ctrl+O` | Abrir um ou mais arquivos |
| `Ctrl+Tab` e `Ctrl+Shift+Tab` | Próxima aba e anterior |
| `Ctrl+1` a `Ctrl+8`, e `Ctrl+9` | Ir para a aba com esse número, e para a última |
| `Ctrl+W` ou botão do meio | Fechar a aba. Pergunta antes se houver alterações não salvas ou um resultado sendo gravado |
| Arrastar uma aba | Mudar a ordem |
| `Ctrl+G` | Ir para linha |
| `Ctrl+Home` e `Ctrl+End` | Início e fim do arquivo |
| `Page Up` e `Page Down` | Mudar de página |
| Setas | Rolar por linha ou para os lados |
| `Ctrl+F` | Abrir a barra lateral na busca; de novo, fechar. `Enter` avança e `Shift+Enter` volta |
| `F3` e `Shift+F3` | Próxima e anterior |
| `Ctrl+Shift+F` | Abrir a barra lateral no filtro |
| `Ctrl+B` | Abrir ou fechar a barra de favoritos |
| `Esc` | Nos campos, fechar a barra lateral; no texto, cancelar a cópia ou desfazer a seleção |
| Arrastar | Selecionar; além da borda, a tela rola |
| Duplo e triplo clique | Selecionar a palavra e a linha |
| Clicar ou arrastar na margem dos números | Selecionar linhas inteiras |
| Botão direito em uma linha | Copiar, ou filtrar pela thread, pelo PID, pela sessão ou pelo horário dela |
| `Shift`+clique | Estender a seleção |
| `Ctrl+A` | Selecionar tudo |
| `Ctrl+C` | Copiar |
| `Ctrl+L` | Ligar, retomar ou desligar o modo ao vivo |
| `Ctrl+E` | Permitir ou encerrar a edição |
| `Ctrl+S` e `Ctrl+Shift+S` | Salvar e Salvar como, durante a edição |
| `Ctrl+Z`, e `Ctrl+Y` ou `Ctrl+Shift+Z` | Desfazer e refazer |
| `Ctrl+X` e `Ctrl+V` | Recortar e colar |

Com o cursor em um campo, `Ctrl+A` e `Ctrl+C` valem para o campo. Com um filtro, só as linhas filtradas são copiadas. Selecionar pausa o modo ao vivo.

A busca e o filtro continuam valendo com a barra lateral fechada. O filtro ativo aparece no alto, e o `×` ao lado dele o desliga.

**Favoritos.** Para cadastrar um log, clique com o botão direito na aba dele, arraste o arquivo para a barra ou use o **+**. O programa troca a data do nome por `{data}`, como em `app.{data}.log`, e mostra qual arquivo abriria hoje. Um nome fixo, como `catalina.out`, também serve. **Adicionar vários de uma pasta…** mostra cada log uma vez, sem repetir os dias. O **+** ao lado de uma categoria cria uma subcategoria dentro dela, em até 10 níveis. Arraste para mudar a ordem ou a categoria: o que está dentro vai junto. O botão direito também move, renomeia e exclui, e **Agrupar com outras…** junta várias categorias em uma nova. O clique duplo, ou `Enter` no favorito selecionado, abre o log de hoje ou vai para a aba em que ele já está. Na categoria, **Abrir todos os de hoje** abre os que existem, inclusive nas subcategorias, e diz quais faltaram. Se forem mais de 10, pergunta antes. No botão direito do favorito, **Dias anteriores** mostra as 10 últimas datas. Com **Ao vivo** ligado, depois da meia-noite a aba continua no log de ontem e avisa quando o de hoje aparece. Ao lado do nome:

- `●`: já está aberto
- `⚠`, com o nome em vermelho: o log de hoje não existe. O clique duplo oferece o mais recente, dizendo a data
- `⊘`: não houve resposta, então não dá para saber
- `…`: verificando

Uma categoria recolhida mostra `⚠` se já se sabe que falta algum log nela. Os favoritos e o tema ficam em `%APPDATA%\RustNotes`, separados para cada usuário e computador.

**Edição.** Todo arquivo abre só para leitura. **Editar → Permitir edição** liga a edição na aba, e o teclado passa a mover o cursor e a escrever. Enquanto ela está ligada, o modo ao vivo e a troca de codificação ficam parados. Com um filtro ativo não dá para escrever, porque as linhas escondidas poderiam ser apagadas sem ninguém ver. Um `●` na aba indica alterações não salvas, e o programa pergunta antes de perdê-las.

**Salvar** grava uma cópia inteira na mesma pasta e só então troca o original por ela, então precisa de espaço livre para o arquivo todo, mais 1 GB. Se algo falhar ou for cancelado antes da troca, o original continua como estava. A codificação, as quebras de linha e os bytes inválidos que você não tocou são mantidos. Se outro programa mexeu no arquivo:

- acrescentou linhas: o RustNotes pergunta antes, e elas ficam no fim
- está com ele aberto para gravar: não salva por cima e oferece **Salvar como**
- diminuiu, reescreveu ou trocou o arquivo: não salva por cima

**Período.** Em **De** e **Até**, escreva `10:14` ou `1014`, para o dia que está na tela, ou `02/01/2026 10:14:03`. Um lado vazio não limita. `Até 10:15` inclui o minuto inteiro. Se o log estiver em ordem, só o trecho do período é lido, e a tela avisa; **Examinar tudo** lê o resto. Se houver linhas fora de ordem, o arquivo inteiro é lido.

**Campos do log.** O valor precisa ser igual ao da coluna: `AS-6` não traz `AS-60`. Para mais de um, use vírgulas. As linhas sem cabeçalho, como as de uma pilha de chamadas, acompanham a linha acima delas. O filtro de texto não faz isso: mostra só as linhas com o termo.

**Extrair…** pede a pasta e o nome e grava as linhas filtradas na ordem do log, com a codificação e as quebras de linha originais. A busca não influi. Enquanto a gravação não termina, o arquivo tem um nome com `rustnotes-parcial`; se ela for cancelada ou falhar, ele é apagado. O log aberto nunca é alterado, nem outro arquivo que esteja em uma aba.

A busca, os filtros, a seleção e o modo ao vivo são de cada aba. Uma aba que não aparece continua trabalhando, mas cede o disco e a rede à que está na tela, e mostra ao lado do nome:

| Sinal | Significado |
|---|---|
| `+312` | Chegaram 312 linhas, com o modo ao vivo ligado |
| `34%` | Trabalho em andamento: contar linhas, filtrar, buscar, descompactar ou gravar um resultado |
| `?` | Há uma pergunta à espera, como a de descompactar um arquivo grande |
| `!` | Houve um erro, ou o arquivo mudou no disco |

Nos campos, `Aa` diferencia maiúsculas de minúsculas e `.*` ativa regex.

Se um arquivo da rede ficar lento, `rustnotes.exe --diagnostico` grava os tempos de leitura em `rustnotes-diagnostico-<número>.csv`, na pasta do usuário. São só números: nada do conteúdo, do nome ou do caminho do arquivo aberto.

## Limitações

- Programas que exigem acesso exclusivo não conseguem gravar no log enquanto ele está aberto aqui. É raro, mas acontece com o `Add-Content` do Windows PowerShell; `Out-File -Append` funciona.
- Em linhas com mais de 16 KB, a busca leva ao começo da linha, e o filtro mostra só o começo dela.
- Cada cópia pode ter até 8 MB de texto. Acima disso, o programa avisa e não copia nada.
- Caracteres nulos são copiados como espaços, porque o Windows cortaria o texto no primeiro deles.
- Na primeira vez que um executável com um nome novo é aberto, ele ocupa cerca de 55 MB a mais. Isso some na abertura seguinte. Foi visto em um computador com placa NVIDIA.
- A meta de menos de 200 MB de memória vale para uma aba. Com vários arquivos grandes abertos, o uso pode passar disso.
- Abrir um arquivo que já está em uma aba leva a ela. Se o caminho estiver escrito de outro jeito, como uma unidade mapeada e `\\servidor`, abrem duas.
- As abas não são lembradas ao fechar o programa.
- O "hoje" dos favoritos é o do computador em que o programa roda. Um log aberto não troca sozinho para o do dia seguinte.
- Nos favoritos, só a data muda no nome. Logs que também trocam por hora ou por número no mesmo dia ainda não são reconhecidos.
- Um log reescrito só depois dos primeiros 4 KB, sem diminuir, não é percebido.
- Se um log da rede for trocado por outro enquanto está aberto, como em uma rotação, só o que já estava na tela continua visível. Para o resto, recarregue ou abra o arquivo antigo pelo nome novo.
- Em arquivos da rede, as linhas só são numeradas pelo botão **Numerar linhas**, porque isso lê o arquivo inteiro. Buscar e filtrar também leem tudo, a não ser com um período.
- Pela rede, **Extrair…** diz antes quanto vai ler.
- O período reconhece datas ISO (`2026-01-02T10:14:03.250-0300`) e do OpenEdge antigo (`[26/01/02@10:14:03.250-0300]`), no começo da linha.
- Uma linha sem cabeçalho a mais de 1 MB da linha que a abre fica sem data e sem campos.
- Ao extrair com o modo ao vivo ligado, uma última linha ainda sem fim fica de fora, com um aviso.
- Se o programa for encerrado à força durante uma gravação, sobra um arquivo com `rustnotes-parcial` no nome. Ele pode ser apagado.

**Na edição:**

- As alterações não salvas se perdem se o programa for encerrado à força, se o Windows desligar ou se a energia cair.
- Não dá para salvar por cima de arquivos somente leitura, criptografados pelo Windows ou com mais de um nome no disco (hard links). **Salvar como** funciona.
- Na rede, salvar por cima espera uns 15 segundos antes de trocar o arquivo, para ver se ainda chegam linhas. Se chegarem, ou se não der para ter certeza, nada é trocado: use **Salvar como**. Um programa que grava só de vez em quando e nunca fecha o arquivo pode não ser percebido em alguns servidores. Nesse caso, pare o programa antes de salvar.
- Salvar mantém as permissões, os atributos e a data de criação. O dono do arquivo e os fluxos alternativos do NTFS não são mantidos.
- Em algumas pastas da rede, a troca é feita em dois passos. Se o programa for encerrado à força entre eles, o original fica inteiro ao lado, com `rustnotes-original` no nome.
- Depois de salvar, as linhas são numeradas de novo.
- Não há substituir texto.

**Em arquivos compactados:**

- `Ctrl+End` espera o pacote ser lido até o fim, com o progresso na tela. `Esc` ou rolar cancela.
- Em um `.tar.gz`, a lista de arquivos só fica completa quando o pacote é lido até o fim, mas já dá para abrir os que apareceram. Se houver um arquivo só, ele abre sozinho no fim dessa leitura.
- Na rede, um pacote comprimido só é lido até onde se rolou. Para o resto, use **Ler até o fim**, busque ou filtre.
- Pacotes com senha, divididos em partes, dentro de outro pacote ou com compressão diferente de Deflate e Deflate64 não abrem.
- Um `.zip` ou `.7z` cortado não abre, porque a lista de arquivos fica no fim. Os outros mostram o que foi possível ler.
- Arquivos guardados sem compressão no `.zip` e no `.tar` não têm a integridade conferida.
- Arquivos esparsos em `.tar` não abrem.

**Só em `.7z`:**

- O arquivo escolhido é descompactado em `%TEMP%\RustNotes`. É preciso ter espaço livre para ele inteiro, mais 1 GB. O texto aparece enquanto isso continua, e **Cancelar descompactação** fecha o texto e apaga o temporário.
- O temporário some ao fechar a aba, ao escolher outro arquivo do pacote e até se o programa for encerrado à força. Depois de uma queda de energia, a sobra é apagada quando o programa for aberto, a partir do dia seguinte.
- Só há uma descompactação por vez. As outras abas mostram "Esperando outra descompactação terminar". Os temporários de todas as abas abertas ocupam o disco juntos.
- Se vários arquivos foram compactados juntos, abrir um do meio exige descompactar antes os que vêm antes dele.
- O programa pergunta antes de descompactar se isso precisar de mais de 64 MB de memória ou se o pacote estiver na rede. Os pacotes criados no nível máximo costumam precisar de mais.
- Abre os métodos LZMA, LZMA2, PPMd e BZip2, com ou sem os filtros comuns. O PPMd é lento.

## O que vai fazer

- Editar e salvar com segurança

## Desenvolvimento

```powershell
cargo test --workspace
```

Para gerar um log de teste: `cargo run --release -p genlog -- 1gb.log --size 1GB`. O git ignora arquivos `.log`.

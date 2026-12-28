# Changelog

Todas as mudanças que importam para quem usa o programa, da mais nova para a mais antiga. Cada versão aparece em
português e em inglês. O formato segue o [Keep a Changelog](https://keepachangelog.com/pt-BR/1.1.0/), e os números de
versão seguem o [Versionamento Semântico](https://semver.org/lang/pt-BR/).

Every change that matters to people using the program, newest first. Each version is written in Portuguese and in
English. The format follows [Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and version numbers follow
[Semantic Versioning](https://semver.org/).

## [0.45.1] — 2026-12-27

### Português

**Corrigido**
- Os ícones de prompts como oh-my-posh, starship e powerlevel10k (casinha, pasta, Git e outros) apareciam como um
  quadrado no terminal. A fonte deles agora vem no programa: não é preciso instalar nada, em nenhum tipo de sessão.

### English

**Fixed**
- The icons of prompts such as oh-my-posh, starship and powerlevel10k (house, folder, Git and others) showed as a square
  in the terminal. Their font now comes with the program: there is nothing to install, in any type of session.

## [0.45.0] — 2026-12-27

### Português

**Adicionado**
- Tipo da sessão, em **Nova sessão**: além de SSH, **WSL** no Windows e **Terminal** no Linux e no Mac, que abrem o
  Linux do WSL ou o terminal do próprio computador, sem servidor nem senha. As abas, a tela dividida, o MultiCast e a
  gravação da saída funcionam igual.
- O navegador de arquivos também funciona nesses dois tipos, inclusive **Seguir a pasta do terminal**.

**Mudou**
- Um cofre com sessões WSL ou Terminal deve ser usado só na 0.45.0 ou mais nova: as versões anteriores tratam essas
  sessões como SSH.

**Corrigido**
- As janelas de perguntas voltam a diminuir quando mostram menos campos, em vez de deixar um vazio.

### English

**Added**
- Session type, in **New session**: besides SSH, **WSL** on Windows and **Terminal** on Linux and Mac, which open the
  WSL's Linux or the computer's own terminal, with no server or password. Tabs, split view, MultiCast and saving the
  output work the same.
- The file browser works in these two types as well, including **Follow the terminal's folder**.

**Changed**
- A vault with WSL or Terminal sessions should only be used in 0.45.0 or newer: earlier versions treat those sessions
  as SSH.

**Fixed**
- Dialogs get shorter again when they show fewer fields, instead of leaving an empty space.

## [0.44.0] — 2026-12-27

### Português

**Adicionado**
- MultiCast: a seta no alto de cada terminal tira a sessão da tela, sem fechar a conexão, e o botão **Adicionar** a traz
  de volta. As duas opções também estão no menu da aba (botão direito). Uma sessão removida não recebe o que é digitado
  no MultiCast; clicar na aba dela a mostra sozinha, e clicar na aba de uma do grupo traz o MultiCast de volta.
- As abas mudam de ordem ao serem arrastadas. Os terminais do MultiCast seguem a mesma ordem.
- Cor na aba, pelo menu dela. A cor também aparece no alto do terminal, no MultiCast e na tela dividida, e dura
  enquanto a aba estiver aberta.
- Vídeo de demonstração no README.

**Mudou**
- Mudar o nome de uma aba vale só para ela: o nome da sessão salva no cofre não muda mais. Para mudar o nome salvo, use
  **Dar um nome…** na lista de sessões.

### English

**Added**
- MultiCast: the arrow at the top of each terminal takes the session off the screen without closing the connection, and
  the **Add** button brings it back. Both are also in the tab's menu (right-click). A removed session doesn't get what is
  typed in MultiCast; clicking its tab shows it alone, and clicking the tab of one in the group brings MultiCast back.
- Tabs change places when dragged. The terminals in MultiCast follow the same order.
- Tab colors, from the tab's menu. The color also shows at the top of the terminal, in MultiCast and in the split view,
  and lasts while the tab is open.
- Demo video in the README.

**Changed**
- Renaming a tab is only for that tab: the name of the session saved in the vault no longer changes. To change the saved
  name, use **Name it…** in the session list.

## [0.43.2] — 2026-12-26

### Português

**Corrigido**
- No Windows, o programa não tinha ícone próprio: fixado na barra de tarefas, aparecia um ícone genérico. Agora o ícone é
  o mesmo dos outros sistemas. Quem já tinha fixado precisa desafixar e fixar de novo.

### English

**Fixed**
- On Windows, the program had no icon of its own: pinned to the taskbar, it showed a generic one. Now it has the same icon
  as on the other systems. Anyone who had already pinned it needs to unpin it and pin it again.

## [0.43.1] — 2026-12-26

### Português

**Adicionado**
- Aviso de versão nova: ao abrir, o programa pergunta ao GitHub qual é a última versão e, se houver uma mais nova, mostra
  o botão **Atualizar**, que abre a página para baixar. Em **Ajustes → Atualizações** dá para desligar isso e para
  verificar na hora. Nada é baixado nem instalado sozinho.
- Passo a passo para configurar o HashiCorp Vault (`docs/howto-vault-hashicorp.md`), com a tela do programa preenchida.

**Corrigido**
- O texto copiado no programa (ao selecionar com o mouse, com Ctrl+Shift+C ou nos campos) não chegava à área de
  transferência do sistema. Agora ele pode ser colado em qualquer lugar.
- No MultiCast, as teclas do fim de conexão não faziam nada. Agora, quando todas as sessões marcadas terminam, Enter ou
  Espaço fecha todas, R reconecta todas e S salva a saída de cada uma num arquivo, na pasta escolhida. Enquanto alguma
  sessão marcada continua aberta, o que você digita vai só para ela, e as encerradas esperam.

**Mudado**
- O título da janela mostra a versão, como em `MAO-SSHClient v.0.43.1`.
- O modo Transmitir passa a se chamar **MultiCast**.
- No MultiCast, cada terminal tem uma borda, com mais espaço entre um e outro; a do terminal ativo é laranja.
- O aviso de fim de conexão mostra uma tecla por linha.

### English

**Added**
- New version notice: when it opens, the program asks GitHub for the latest version and, if there is a newer one, shows
  the **Update** button, which opens the download page. **Settings → Updates** turns this off and checks on the spot.
  Nothing is downloaded or installed on its own.
- Step-by-step guide to setting up HashiCorp Vault (`docs/howto-vault-hashicorp.md`, in Portuguese), with the program's
  screen filled in.

**Fixed**
- Text copied in the program (by selecting with the mouse, with Ctrl+Shift+C or in the fields) never reached the system
  clipboard. Now it can be pasted anywhere.
- In MultiCast, the end-of-connection keys did nothing. Now, once every checked session has ended, Enter or Space closes
  them all, R reconnects them all and S saves the output of each one to a file, in the folder you choose. While any
  checked session is still open, what you type goes only to it, and the ended ones wait.

**Changed**
- The window title shows the version, as in `MAO-SSHClient v.0.43.1`.
- The Broadcast mode is now called **MultiCast**.
- In MultiCast, each terminal has a border, with more space between them; the active terminal's is orange.
- The end-of-connection notice shows one key per line.

## [0.42.0] — 2026-12-25

### Português

**Adicionado**
- O programa agora fala inglês dos EUA, além de português do Brasil. Ele segue o idioma do sistema, e em
  **Ajustes → Idioma** dá para fixar um dos dois; a tela muda na hora.
- Opção `--lang pt-BR|en-US` para abrir o programa num idioma só daquela vez.
- Pacote `.rpm` para Red Hat, Rocky, Alma (versão 8 em diante) e Fedora.
- A receita do GitHub gera os quatro pacotes (Windows, Ubuntu/Debian, Red Hat/Fedora e Mac) a cada envio e publica o
  release de cada versão nova enviada para `main`.
- O programa do Windows também pode ser gerado no Linux.
- README e guia do administrador do Vault (`VAULT.md`) em português e inglês, e este CHANGELOG.
- Troca de chaves pós-quântica por padrão: cada conexão tenta primeiro ML-KEM (OpenSSH 10) e sntrup761
  (OpenSSH 9.0 a 9.8), e só usa um método clássico quando o servidor não oferece nenhum dos dois. A barra de status
  mostra qual foi usado.
- Licença MIT. As licenças das bibliotecas usadas aparecem em **Ajuda → Licenças** e vão dentro de cada pacote
  (`THIRD-PARTY-LICENSES.txt`).

**Mudado**
- Novo nome: **MAO-SSHClient** (antes Rusty SSH). Os arquivos para baixar, o comando do Linux (`mao-sshclient`) e o
  aplicativo do Mac mudaram de nome. Um cofre e uma pasta de logs com o nome antigo continuam sendo usados.
- Nomes padrão no Vault da empresa: `secret/mao-sshclient` e a função `mao-sshclient`. Quem já tinha configurado o
  Vault no programa, com o endereço preenchido, continua com os nomes antigos; num cofre em que ele nunca foi
  configurado, os nomes novos entram sozinhos; o `VAULT.md` explica o que fazer num Vault preparado antes.
- Os pacotes `.deb` funcionam a partir do Ubuntu 20.04 e do Debian 10 (antes, só no Ubuntu 26.04 em diante).
- O modo de digitar em vários terminais ao mesmo tempo se chama **Transmitir**.
- Novo aviso de fim de conexão no terminal, com as mesmas teclas: Enter ou Espaço fecha, R conecta de novo, S guarda
  a saída num arquivo.

**Segurança**
- Um download não apaga mais, sem aviso, um arquivo com o nome temporário (`.parcial`) que já existia na pasta.
- Arquivos `.doc`, `.xls` e `.ppt` vindos do servidor, que podem trazer macros, abrem como texto, e não mais no Office.

### English

**Added**
- The program now speaks US English as well as Brazilian Portuguese. It follows the system's language, and
  **Settings → Language** pins either one; the screen switches at once.
- `--lang pt-BR|en-US` option to open the program in a language just that one time.
- `.rpm` package for Red Hat, Rocky, Alma (version 8 and later) and Fedora.
- The GitHub workflow builds the four packages (Windows, Ubuntu/Debian, Red Hat/Fedora and Mac) on every push and
  publishes the release of each new version pushed to `main`.
- The Windows program can also be built on Linux.
- README and the Vault administrator's guide (`VAULT.md`) in Portuguese and English, and this CHANGELOG.
- Post-quantum key exchange by default: every connection first tries ML-KEM (OpenSSH 10) and sntrup761
  (OpenSSH 9.0 to 9.8), and uses a classic method only when the server offers neither. The status bar shows which
  one was used.
- MIT license. The licenses of the libraries used are shown in **Help → Licenses** and ship inside every package
  (`THIRD-PARTY-LICENSES.txt`).

**Changed**
- New name: **MAO-SSHClient** (formerly Rusty SSH). The download files, the Linux command (`mao-sshclient`) and the Mac
  app were renamed. A vault and a log folder under the old name are still used.
- Default names in the company's Vault: `secret/mao-sshclient` and the role `mao-sshclient`. Anyone who had already set
  up Vault in the program, with its address filled in, keeps the old names; in a vault where it was never set up, the
  new names come in on their own; `VAULT.md` explains what to do with a Vault prepared before.
- The `.deb` packages run on Ubuntu 20.04 and Debian 10 and later (before, only Ubuntu 26.04 and later).
- The mode for typing into several terminals at once is called **Broadcast**.
- New end-of-connection notice in the terminal, with the same keys: Enter or Space closes, R connects again, S keeps
  the output in a file.

**Security**
- A download no longer silently deletes a file that already had the temporary name (`.parcial`) in the folder.
- `.doc`, `.xls` and `.ppt` files from the server, which can carry macros, open as text instead of in Office.

## [0.3.1]

### Português

Versão feita fora deste projeto, como Rusty SSH. O código dela não está aqui, então suas mudanças não estão
registradas.

### English

A version made outside this project, as Rusty SSH. Its code is not here, so its changes are not recorded.

## [0.3.0]

### Português

Primeira versão registrada, ainda como **Rusty SSH**, só em português.

- Terminais em abas, com a tela dividida em 1, 2 ou 4 partes, e um modo para digitar em vários ao mesmo tempo.
- Navegador de arquivos (SFTP): enviar, baixar, editar, renomear e apagar.
- Cofre criptografado (Argon2id e XChaCha20-Poly1305) com conexões, senhas e chaves; exportar e importar.
- Login por senha, chave, código (keyboard-interactive) e servidor de salto; aviso forte se a identidade do servidor
  mudar.
- Acesso temporário assinado pelo HashiCorp Vault da empresa.
- Gravação da saída das sessões em arquivos `.log`.
- Programa do Windows; pacotes para Ubuntu 26.04 e para Mac com processador Apple.

### English

First recorded version, still as **Rusty SSH**, in Portuguese only.

- Terminals in tabs, with the screen split in 1, 2 or 4 panes, and a mode to type into several at once.
- File browser (SFTP): upload, download, edit, rename and delete.
- Encrypted vault (Argon2id and XChaCha20-Poly1305) with connections, passwords and keys; export and import.
- Sign-in with password, key, one-time codes (keyboard-interactive) and jump host; a strong warning if the server's
  identity changes.
- Temporary access signed by the company's HashiCorp Vault.
- Session output saved to `.log` files.
- Windows program; packages for Ubuntu 26.04 and for Macs with Apple silicon.

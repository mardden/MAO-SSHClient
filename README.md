# MAO-SSHClient

[Português (Brasil)](#português-brasil) · [English (US)](#english-us) · [CHANGELOG](CHANGELOG.md) · [Licença / License: MIT](LICENSE) · [Licenças de terceiros / Third-party licenses](THIRD-PARTY-LICENSES.txt)

---

## Português (Brasil)

Cliente SSH com navegador de arquivos (SFTP), tela dividida, MultiCast (digitar em vários terminais ao mesmo tempo) e um cofre criptografado para as conexões.
Também abre o WSL (no Windows) e o terminal do próprio computador (no Linux e no Mac), com os arquivos ao lado.
Funciona no Windows, no Linux e no Mac, em português do Brasil e em inglês dos EUA.

![Vídeo do programa em uso: cofre, HashiCorp Vault, tela dividida, MultiCast, abas, arquivos e bloqueio, com servidores fictícios](docs/img/demo-pt-BR.webp)

### Instalar

Os pacotes prontos de cada versão ficam na [página de releases](https://github.com/mardden/MAO-SSHClient/releases) do projeto no GitHub.

| Sistema | Arquivo | Como instalar |
|---|---|---|
| Windows 10 e 11 (64 bits) | `MAO-SSHClient_<versão>_windows-x64.exe` | É só copiar e abrir; não tem instalador |
| Ubuntu 20.04+, Debian 10+ | `mao-sshclient_<versão>_amd64.deb` | `sudo apt install ./mao-sshclient_<versão>_amd64.deb` |
| Red Hat, Rocky, Alma 8+, Fedora | `mao-sshclient-<versão>-1.x86_64.rpm` | `sudo dnf install ./mao-sshclient-<versão>-1.x86_64.rpm` |
| Mac com processador Apple (M1+), macOS 11+ | `MAO-SSHClient_<versão>_mac-arm64.zip` | Abra o `.zip` e arraste **MAO-SSHClient** para Aplicativos |

Para remover no Linux: `sudo apt remove mao-sshclient` ou `sudo dnf remove mao-sshclient`.

Os pacotes não têm assinatura paga, então o sistema pode avisar na primeira vez:

- **Windows:** o Windows ou o antivírus pode avisar que o editor é desconhecido.
- **Mac:** o macOS bloqueia na primeira vez. Tente abrir o programa, vá em **Ajustes do Sistema → Privacidade e
  Segurança** e escolha **Abrir Mesmo Assim**. Se ainda assim não abrir, rode no Terminal
  `xattr -dr com.apple.quarantine "/Applications/MAO-SSHClient.app"`. Depois permita o acesso à rede local, sem o qual
  ele não alcança servidores da própria rede.

### Idioma

O programa segue o idioma do sistema: português num sistema em português, inglês em qualquer outro. Para fixar um
idioma, use **Ajustes → Idioma**; a escolha vale para este computador e a tela muda na hora. A opção
`--lang pt-BR` ou `--lang en-US` abre o programa num idioma só daquela vez.

### Usar

- `--vault <arquivo>` abre um cofre em outro lugar (um pen drive, por exemplo).
- `--screenshot <imagem.png>` abre a janela, salva uma imagem dela e fecha.
- `--lang pt-BR|en-US` escolhe o idioma só desta vez.

Em **Nova sessão**, o **Tipo** diz o que a sessão abre:

| Tipo | Onde aparece | O que abre |
|---|---|---|
| **SSH** | Windows, Linux e Mac | um servidor |
| **WSL** | Windows | um Linux instalado no WSL; dá para escolher qual, e com que usuário |
| **Terminal** | Linux e Mac | o terminal deste computador, na pasta pessoal |

WSL e Terminal não pedem servidor nem senha, e usam as mesmas abas, tela dividida, MultiCast e navegador de arquivos.
Nesses dois, os arquivos são os do seu computador: o que for apagado não vai para a lixeira. No WSL, o navegador usa o
usuário padrão do Linux e não mostra dono nem permissões. Uma sessão levada para um sistema que não tem aquele tipo
continua na lista, mas não abre.

No **MultiCast**, a seta no alto de cada terminal tira a sessão da tela, e **Adicionar** a traz de volta; a conexão
continua aberta. Arraste uma **aba** para mudar a ordem; com o botão direito nela, dá para escolher uma cor e mudar o
nome. O nome vale só para aquela aba: o da sessão salva no cofre não muda.

O cofre é um único arquivo; **Ajustes** mostra onde ele está. Copie-o para levar as conexões a outro computador.
Sem a senha mestra não há como abri-lo.

Em **Ajustes** também dá para **exportar** o cofre (um arquivo criptografado, com a mesma senha mestra) e **importar**
outro: as sessões dele entram no cofre atual. Em um computador sem cofre, a primeira tela oferece importar o arquivo
inteiro.

Ao abrir, o programa pergunta ao GitHub se há uma **versão nova** e, se houver, mostra o botão **Atualizar**, que abre a
página para baixar. Nenhum dado seu é enviado, e nada é baixado sozinho. Em **Ajustes → Atualizações** dá para desligar
isso ou verificar na hora.

**Ajustes → Saída das sessões** salva o que cada sessão mostra em `nomedasessao-AAAAMMDD-HHMMSS.log`, na pasta
escolhida. Vai só o texto, sem cores nem programas de tela cheia (editores, monitores), e sem criptografia.

Cada conexão tenta primeiro uma troca de chaves **pós-quântica**, que protege o que passa por ela contra quem guardar o
tráfego hoje para decifrá-lo com um computador quântico no futuro: ML-KEM (servidores com OpenSSH 10) ou sntrup761
(OpenSSH 9.0 a 9.8). Um servidor sem nenhuma das duas recebe um método clássico, e a conexão funciona do mesmo jeito.
A barra de baixo diz qual foi usada.

O programa se chamava **Rusty SSH** até a versão 0.3. Um cofre criado com o nome antigo continua sendo aberto
normalmente.

### Servidores do Vault da empresa

O botão **Vault** entra no HashiCorp Vault da empresa com a conta da pessoa, lista os servidores liberados para ela e
conecta com um acesso temporário assinado pelo Vault, sem nenhuma chave de servidor no computador.
O administrador prepara o Vault e os servidores seguindo o passo a passo
[Como configurar o HashiCorp Vault](docs/howto-vault-hashicorp.md); o [guia do administrador](VAULT.md) traz a
referência completa.

### Compilar

Precisa do [Rust](https://rustup.rs). O mesmo comando vale para Windows, Linux e macOS:

    cargo build --release

O programa fica em `target/release/`. No Linux basta ter também um compilador C (`gcc`).

Os pacotes são feitos por estas receitas, todas com resultado em `dist/`:

- **Windows:** `sh packaging/windows/build-exe.sh`, no Git Bash do Windows ou no Linux (que precisa do que o começo do
  script lista).
- **Ubuntu e Debian:** `sh packaging/linux/build-deb.sh`, no Linux.
- **Red Hat, Rocky, Alma e Fedora:** `sh packaging/linux/build-rpm.sh`, no Linux.
- **Mac:** `sh packaging/macos/build-app.sh`, em um Mac ou no Linux.
- **Todos de uma vez, com os testes:** `sh tools/pack.sh`, no Linux.

As receitas do Linux precisam do que o começo de `packaging/linux/build-program.sh` lista.

No GitHub, a receita `.github/workflows/build.yml` roda a cada envio (push): testa nos três sistemas e gera os quatro
pacotes, que ficam na página da execução. Quando o envio é para `main` e a versão do `Cargo.toml` ainda não tem
release, ela também publica o release `v<versão>` com os quatro arquivos e marca o envio com essa versão. Para lançar
uma versão nova, mude `version` no `Cargo.toml`, registre as mudanças no `CHANGELOG.md` e envie para `main`. Se o
GitHub não tiver um Mac livre a tempo, a receita `retry.yml` tenta de novo sozinha, até três vezes.

### Testar

`cargo test` conecta de verdade a um pequeno servidor SSH que existe só dentro dos testes.
No Linux, `tools/real-vault.sh` testa o acesso assinado com um HashiCorp Vault e um OpenSSH de verdade, temporários.

---

## English (US)

SSH client with a file browser (SFTP), split view, MultiCast (typing into several terminals at once) and an encrypted vault for your connections.
It also opens the WSL (on Windows) and the computer's own terminal (on Linux and Mac), with the files beside it.
Runs on Windows, Linux and Mac, in Brazilian Portuguese and US English.

![Video of the program in use: vault, HashiCorp Vault, split view, MultiCast, tabs, files and locking, with made-up servers](docs/img/demo-en-US.webp)

### Install

Ready-made packages for each version are on the project's [GitHub releases page](https://github.com/mardden/MAO-SSHClient/releases).

| System | File | How to install |
|---|---|---|
| Windows 10 and 11 (64-bit) | `MAO-SSHClient_<version>_windows-x64.exe` | Just copy it and open it; there is no installer |
| Ubuntu 20.04+, Debian 10+ | `mao-sshclient_<version>_amd64.deb` | `sudo apt install ./mao-sshclient_<version>_amd64.deb` |
| Red Hat, Rocky, Alma 8+, Fedora | `mao-sshclient-<version>-1.x86_64.rpm` | `sudo dnf install ./mao-sshclient-<version>-1.x86_64.rpm` |
| Mac with Apple silicon (M1+), macOS 11+ | `MAO-SSHClient_<version>_mac-arm64.zip` | Open the `.zip` and drag **MAO-SSHClient** to Applications |

To remove it on Linux: `sudo apt remove mao-sshclient` or `sudo dnf remove mao-sshclient`.

The packages have no paid signature, so the system may warn you the first time:

- **Windows:** Windows or your antivirus may say the publisher is unknown.
- **Mac:** macOS blocks it the first time. Try to open it, go to **System Settings → Privacy & Security** and choose
  **Open Anyway**. If it still won't open, run `xattr -dr com.apple.quarantine "/Applications/MAO-SSHClient.app"` in
  Terminal. Then allow local network access, or it can't reach servers on your own network.

### Language

The program follows the system's language: Portuguese on a Portuguese system, English on any other. To pin a language,
use **Settings → Language**; the choice applies to this computer and the screen switches at once. The option
`--lang pt-BR` or `--lang en-US` opens the program in a language just that one time.

### Use

- `--vault <file>` opens a vault somewhere else (a USB drive, for example).
- `--screenshot <picture.png>` opens the window, saves a picture of it and closes.
- `--lang pt-BR|en-US` picks the language just this once.

In **New session**, the **Type** says what the session opens:

| Type | Where it shows | What it opens |
|---|---|---|
| **SSH** | Windows, Linux and Mac | a server |
| **WSL** | Windows | a Linux installed in the WSL; you can choose which one, and which user |
| **Terminal** | Linux and Mac | this computer's own terminal, in the home folder |

WSL and Terminal ask for no server or password, and use the same tabs, split view, MultiCast and file browser. In these
two, the files are your computer's own: what you delete doesn't go to the trash. In the WSL, the browser uses the
Linux's default user and shows no owner or permissions. A session taken to a system without that type stays in the
list, but doesn't open.

In **MultiCast**, the arrow at the top of each terminal takes the session off the screen, and **Add** brings it back; the
connection stays open. Drag a **tab** to change the order; right-click it to pick a color and rename it. The name is only
for that tab: the one saved in the vault doesn't change.

The vault is a single file; **Settings** shows where it is. Copy it to take your connections to another computer.
Without the master password there is no way to open it.

**Settings** can also **export** the vault (an encrypted file, with the same master password) and **import** another:
its sessions join the current vault. On a computer with no vault, the first screen offers to import the whole file.

When it opens, the program asks GitHub whether there is a **new version** and, if so, shows the **Update** button, which
opens the download page. None of your data is sent, and nothing is downloaded on its own. **Settings → Updates** turns
this off or checks on the spot.

**Settings → Session output** saves what each session shows to `sessionname-YYYYMMDD-HHMMSS.log`, in the chosen folder.
Only the text goes there, without colors or full-screen programs (editors, monitors), and without encryption.

Every connection first tries a **post-quantum** key exchange, which protects what goes through it from anyone who
records the traffic today to decrypt it with a quantum computer later: ML-KEM (servers with OpenSSH 10) or sntrup761
(OpenSSH 9.0 to 9.8). A server with neither gets a classic method, and the connection works just the same. The bar at
the bottom says which one was used.

The program was called **Rusty SSH** up to version 0.3. A vault created under the old name still opens normally.

### The company's Vault servers

The **Vault** button signs in to the company's HashiCorp Vault with the person's own account, lists the servers they
may use and connects with temporary access signed by Vault, with no server key on the computer.
The administrator sets up Vault and the servers following the [administrator's guide](VAULT.md#english-us). There is
also a [step-by-step guide](docs/howto-vault-hashicorp.md), in Portuguese.

### Build

You need [Rust](https://rustup.rs). The same command works on Windows, Linux and macOS:

    cargo build --release

The program ends up in `target/release/`. On Linux you also need a C compiler (`gcc`).

The packages are made by these scripts, all writing to `dist/`:

- **Windows:** `sh packaging/windows/build-exe.sh`, in Git Bash on Windows or on Linux (which needs what the top of
  the script lists).
- **Ubuntu and Debian:** `sh packaging/linux/build-deb.sh`, on Linux.
- **Red Hat, Rocky, Alma and Fedora:** `sh packaging/linux/build-rpm.sh`, on Linux.
- **Mac:** `sh packaging/macos/build-app.sh`, on a Mac or on Linux.
- **All at once, with the tests:** `sh tools/pack.sh`, on Linux.

The Linux scripts need what the top of `packaging/linux/build-program.sh` lists.

On GitHub, `.github/workflows/build.yml` runs on every push: it tests on the three systems and builds the four
packages, which stay on the run's page. When the push is to `main` and the version in `Cargo.toml` has no release yet,
it also publishes the release `v<version>` with the four files and tags the commit with that version. To ship a new
version, change `version` in `Cargo.toml`, record the changes in `CHANGELOG.md` and push to `main`. If GitHub has no
Mac free in time, `retry.yml` tries again by itself, up to three times.

### Test

`cargo test` really connects to a small SSH server that exists only inside the tests.
On Linux, `tools/real-vault.sh` tests signed access with a real, temporary HashiCorp Vault and OpenSSH.

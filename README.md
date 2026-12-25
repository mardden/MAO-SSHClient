# MAO-SSHClient

Cliente SSH com navegador de arquivos (SFTP), tela dividida, MultiExec e um cofre criptografado para as conexões.

## Compilar

Precisa do [Rust](https://rustup.rs). O mesmo comando vale para Windows, Linux e macOS:

    cargo build --release

O programa fica em `target/release/`. No Linux basta ter também um compilador C (`gcc`).

Para o Windows, `sh packaging/windows/build-exe.sh` cria em `dist/` um programa de arquivo único, sem instalador: é só
copiar e abrir. Roda no Git Bash do Windows ou no Linux (que precisa do que o começo do script lista). Ele não tem
assinatura paga, então o Windows ou o antivírus pode avisar na primeira vez.

Os pacotes do Linux são feitos no Linux e servem para computadores de 64 bits (Intel/AMD). Precisam do que o começo de
`packaging/linux/build-program.sh` lista.

- **Ubuntu e Debian** (Ubuntu 20.04, Debian 10 e mais novos): `sh packaging/linux/build-deb.sh`.
  Para instalar: `sudo apt install ./mao-sshclient_0.42.0_amd64.deb`. Para remover: `sudo apt remove mao-sshclient`.
- **Red Hat, Rocky, Alma e Fedora** (versão 8 e mais novas): `sh packaging/linux/build-rpm.sh`.
  Para instalar: `sudo dnf install ./mao-sshclient-0.42.0-1.x86_64.rpm`. Para remover: `sudo dnf remove mao-sshclient`.

Para Macs com processador Apple (M1 em diante, macOS 11 ou mais novo), `sh packaging/macos/build-app.sh` cria o
aplicativo em `dist/`, tanto em um Mac como no Linux. Para instalar: abra o `.zip` no Mac e arraste **MAO-SSHClient** para
Aplicativos. Ele não tem a assinatura paga da Apple, então o macOS o bloqueia na primeira vez: tente abri-lo, vá em
**Ajustes do Sistema → Privacidade e Segurança** e escolha **Abrir Mesmo Assim**. Se ainda assim não abrir, rode no
Terminal `xattr -dr com.apple.quarantine "/Applications/MAO-SSHClient.app"`. Depois permita o acesso à rede local, sem o qual
ele não alcança servidores da própria rede.

No GitHub, a receita `.github/workflows/build.yml` roda a cada envio (push): testa nos três sistemas e gera os quatro
pacotes (Windows, Ubuntu/Debian, Red Hat/Fedora e Mac), que ficam na página da execução. Quando o envio é para `main` e a
versão do `Cargo.toml` ainda não tem release, ela também publica o release `v<versão>` com os quatro arquivos e marca
o envio com essa versão. Para lançar uma versão nova, basta mudar `version` no `Cargo.toml` e enviar para `main`.

## Usar

- `--vault <arquivo>` abre um cofre em outro lugar (um pen drive, por exemplo).
- `--screenshot <imagem.png>` abre a janela, salva uma imagem dela e fecha.

O cofre é um único arquivo; **Ajustes** mostra onde ele está. Copie-o para levar as conexões a outro computador.
Sem a senha mestra não há como abri-lo.

Em **Ajustes** também dá para **exportar** o cofre (um arquivo criptografado, com a mesma senha mestra) e **importar** outro:
as sessões dele entram no cofre atual. Em um computador sem cofre, a primeira tela oferece importar o arquivo inteiro.

**Ajustes → Saída das sessões** salva o que cada sessão mostra em `nomedasessao-AAAAMMDD-HHMMSS.log`, na pasta escolhida.
Vai só o texto, sem cores nem programas de tela cheia (editores, monitores), e sem criptografia.

## Servidores do Vault da empresa

O botão **Vault** entra no HashiCorp Vault da empresa com a conta da pessoa, lista os servidores liberados para ela e
conecta com um acesso temporário assinado pelo Vault, sem nenhuma chave de servidor no computador.
O administrador prepara o Vault e os servidores seguindo o guia `VAULT.md`.

## Testar

`cargo test` conecta de verdade a um pequeno servidor SSH que existe só dentro dos testes.
No Linux, `tools/real-vault.sh` testa o acesso assinado com um HashiCorp Vault e um OpenSSH de verdade, temporários.

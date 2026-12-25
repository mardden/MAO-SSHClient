# Rusty SSH

Cliente SSH com navegador de arquivos (SFTP), tela dividida, MultiExec e um cofre criptografado para as conexões.

## Compilar

Precisa do [Rust](https://rustup.rs). O mesmo comando vale para Windows, Linux e macOS:

    cargo build --release

O programa fica em `target/release/`. No Linux basta ter também um compilador C (`gcc`).

Para o Windows, `sh packaging/windows/build-exe.sh` (no Git Bash) cria em `dist/` um programa de arquivo único, sem
instalador: é só copiar e abrir. Ele não tem assinatura paga, então o Windows ou o antivírus pode avisar na primeira vez.

Para o Ubuntu, `sh packaging/linux/build-deb.sh` (rodado no Linux) cria o instalador em `dist/`. Ele serve para a
versão do Ubuntu em que foi criado e para as mais novas; o de `dist/` foi feito no Ubuntu 26.04 (64 bits, Intel/AMD).
Para instalar: `sudo apt install ./rusty-ssh_0.3.0_amd64.deb`. Para remover: `sudo apt remove rusty-ssh`.

Para Macs com processador Apple (M1 em diante, macOS 11 ou mais novo), `sh packaging/macos/build-app.sh` cria o
aplicativo em `dist/`, tanto em um Mac como no Linux. Para instalar: abra o `.zip` no Mac e arraste **Rusty SSH** para
Aplicativos. Ele não tem a assinatura paga da Apple, então o macOS o bloqueia na primeira vez: tente abri-lo, vá em
**Ajustes do Sistema → Privacidade e Segurança** e escolha **Abrir Mesmo Assim**. Se ainda assim não abrir, rode no
Terminal `xattr -dr com.apple.quarantine "/Applications/Rusty SSH.app"`. Depois permita o acesso à rede local, sem o qual
ele não alcança servidores da própria rede.

O arquivo `.github/workflows/build.yml` compila e testa nos três sistemas se o projeto for para o GitHub.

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

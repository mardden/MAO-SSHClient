# MAO-SSHClient: guia para quem mantém o código

Cliente SSH de janela em Rust (eframe/egui) para Windows, Linux e macOS: terminais, navegador de arquivos SFTP, tela
dividida, MultiCast (digitar em vários terminais), cofre criptografado e acesso temporário assinado pelo HashiCorp Vault. O comportamento segue um
cliente SSH comercial para Windows, estudado antes; o que veio dele está em `MECHANICS.md` e `mechanics.json`, com a
origem de cada valor. Esses dois arquivos ficam só no computador de quem mantém o projeto: estão no `.gitignore` e
nunca vão para o repositório, que é público.

A pessoa dona do projeto não programa e escreve em português: explique resultados sem código.

## Onde está cada coisa

| Arquivo | Conteúdo |
|---|---|
| `src/main.rs` | opções de linha de comando e abertura da janela |
| `src/app.rs` | janela principal, abas, divisão, MultiCast, atalhos, ações |
| `src/sidebar.rs` | lateral: sessões salvas e navegador de arquivos |
| `src/dialogs.rs` | todas as perguntas e formulários; aparece um por vez |
| `src/session.rs` | o que a tela sabe de cada conexão aberta |
| `src/ssh.rs` | uma conexão: identidade do servidor, login, terminal, keepalive |
| `src/local.rs` | terminal deste computador, sem servidor: WSL no Windows, o shell da pessoa no Linux e no Mac |
| `src/localfs.rs` | os arquivos desse terminal, entregues ao navegador como se fosse um servidor |
| `src/sftp.rs` | listar, enviar, receber e alterar arquivos |
| `src/term.rs` | emulador de terminal: teclado, cores, desenho |
| `src/record.rs` | grava a saída das sessões em `.log` |
| `src/vault.rs` | cofre local (Argon2id + XChaCha20-Poly1305), exportar e importar |
| `src/company.rs` | HashiCorp Vault: login, lista de servidores, assinatura da chave |
| `src/update.rs` | pergunta ao GitHub se há versão nova (só avisa, não baixa) |
| `src/theme.rs` | cores, fontes e componentes comuns |
| `src/fonts/` | a fonte dos ícones de prompts (Nerd Fonts) e as licenças dela |
| `src/i18n.rs` | os dois idiomas: escolha, idioma do sistema, `tr!` e `trf!` |
| `src/demo.rs` | só com `--features devtools`: cenas com servidores de teste |
| `src/video.rs` | só com `--features devtools`: o roteiro do vídeo do README (`tools/demo_video.py` o grava) |
| `tests/` | testes de conexão; `tests/support/` tem um servidor SSH/SFTP e um Vault de mentira |
| `docs/` | passo a passo do Vault, em português; a imagem dele vem da cena `howto-vault` |
| `packaging/` | receitas dos pacotes de Windows, Ubuntu e Mac |
| `build.rs` | grava o ícone dentro do `.exe`; o desenho se refaz com `packaging/windows/icon.py` |

## Compilar e testar

    cargo build
    cargo test
    target/debug/mao-sshclient --screenshot foto.png

- `--screenshot` abre a janela sem tomar o foco, salva a imagem e fecha. Mantenha funcionando: é a forma de ver a tela.
- Cenas prontas: `cargo build --features devtools` e `sh tools/shots.sh four multi files transfer`; as fotos vão para
  `shots/` e a lista de cenas está em `src/demo.rs`. Depois rode `cargo build` de novo, para o programa ficar sem `--demo`.
- `python3 tools/demo_video.py pt-BR` e `… en-US` (depois de compilar com `devtools`; precisa do Pillow) refazem os
  vídeos do README, `docs/img/demo-<idioma>.webp`. Refaça os dois quando a tela mudar e confira que nada da pessoa
  aparece neles: o repositório é público.
- `sh tools/pack.sh` (Linux) roda todos os testes e cria os pacotes do Ubuntu/Debian (.deb), Red Hat/Fedora (.rpm),
  Windows e Mac em `dist/`.
- `sh packaging/windows/build-exe.sh` cria o programa final do Windows em `dist/`: no Windows (Git Bash) com as
  ferramentas da Microsoft; no Linux com zig e `cargo-zigbuild`.
- Os pacotes do Linux usam a biblioteca C 2.28, para rodar em Ubuntu 20.04, Debian 10, Red Hat 8 e mais novos.
  Ferramentas: zig, `cargo install --locked cargo-zigbuild cargo-generate-rpm apple-codesign`, e
  `rustup target add x86_64-pc-windows-gnu aarch64-apple-darwin`.
- `sh packaging/licenses/make.sh` reescreve o `THIRD-PARTY-LICENSES.txt`, com a licença de cada biblioteca usada (precisa
  de `cargo install --locked cargo-about --features cli`). Rode sempre que o `Cargo.lock` mudar: o arquivo vai dentro do
  programa (Ajuda → Licenças) e dos pacotes, e o GitHub recusa um arquivo desatualizado. Uma biblioteca com licença
  fora da lista de `packaging/licenses/about.toml` para a geração: veja a licença antes de acrescentá-la.
- `python -I tools/check_mac_signature.py dist/<pacote do Mac>.zip` confere a assinatura do pacote do Mac.
- `bash tools/real-vault.sh <pasta com um openssh-server descompactado>` (Linux) roda o teste marcado como `ignored`,
  com um HashiCorp Vault e um OpenSSH de verdade, temporários.
- `cargo test --test clipboard -- --ignored` confere se o que é copiado chega ao sistema. Ele troca o que está na área
  de transferência do computador, por isso só roda quando pedido.
- Compilado até aqui com Rust 1.101.0. Para criar o pacote do Mac no Linux, veja o começo de
  `packaging/macos/build-app.sh`.

**Kaspersky no Windows:** ele bloqueia e apaga o executável do teste `connection` (falso positivo
`VHO:Trojan.Win32.Convagent.gen`). Não desligue nem contorne o antivírus: no Windows rode `cargo test --lib` e
`cargo test --test company`, confira as conexões com as cenas de `devtools` e rode `connection` no Linux.

Se `cargo build` der "Acesso negado", o programa está aberto e trava o arquivo. Não o encerre: há sessões da pessoa nele.

## Decisões que devem continuar

- O cofre inteiro é cifrado, inclusive endereços e usuários. Mudou o formato? Continue abrindo os cofres antigos.
- O programa se chamava Rusty SSH até a versão 0.3; o nome MAO-SSHClient começa na 0.42.0. Um cofre que só existe na
  pasta antiga (`rusty-ssh`) e logs na pasta antiga (`Rusty SSH/logs`) continuam sendo usados; não remova essa
  compatibilidade. O nome de exibição é `MAO-SSHClient`; o comando, os pacotes do Linux e os nomes no Vault da empresa
  usam `mao-sshclient`.
- O token e as chaves do HashiCorp Vault ficam só na memória; nunca vão para o disco.
- Servidor desconhecido só é usado depois de um "sim"; identidade trocada gera um aviso forte.
- A troca de chaves tenta primeiro os métodos pós-quânticos (`KEX_ORDER` em `src/ssh.rs`: ML-KEM, depois sntrup761) e
  só então os clássicos, para nenhum servidor ficar de fora. Não tire nem rebaixe os pós-quânticos. Para conferir com
  um OpenSSH de verdade, veja o teste `post_quantum_with_a_real_openssh` em `tests/connection.rs`.
- Se o acesso assinado falhar, não tente a senha por conta própria.
- Downloads chegam com nome temporário; um interrompido nunca parece completo.
- Toda mudança vale por igual no Windows, no Linux e no Mac: mesma função, mesma aparência e mesma versão nos quatro
  pacotes. Nada é feito só para um sistema, a não ser o que o próprio sistema exige; antes de dar uma mudança por
  pronta, crie os pacotes de todos com `sh tools/pack.sh`.
- Fim de sessão: Enter ou Espaço fecha, R reconecta, S salva a saída. No MultiCast, as teclas valem para todas as
  sessões marcadas, quando todas terminaram; enquanto uma continua aberta, a digitação vai só para ela.
- Uma sessão removida do MultiCast (`Tab::in_multi`) nunca recebe o que é digitado nele, marcada ou não. O terminal com o
  teclado é sempre um dos que estão na tela.
- O nome e a cor dados a uma aba valem só para ela, enquanto estiver aberta; o nome no cofre só muda pela lista de sessões.
- No GitHub, o Mac é testado no mesmo trabalho que monta o pacote dele, para pedir um computador só (há poucos). Quando
  nenhum fica livre, `.github/workflows/retry.yml` tenta de novo; nunca quando um teste falhou de verdade.
- O tipo da sessão (`Kind`) usa o mesmo código nos três sistemas; só a opção oferecida muda (`Kind::local`). Uma sessão
  guardada em outro sistema continua na lista e, ao abrir, diz por que não pode; nunca abre outra coisa no lugar.
- O navegador de arquivos (`sftp.rs`) é um só para SSH, WSL e Terminal. No WSL, o Windows não segue os atalhos do Linux:
  quem segue é um pequeno comando no próprio WSL. Enviar um arquivo sobre ele mesmo nunca pode apagá-lo.
- Para conferir o WSL no Windows: compile com `devtools` e rode as cenas `local-files`, `local-link` e `local-change`.
- Testes e cenas usam só servidores deste computador, nunca endereços reais. Não abra o cofre da pessoa em testes:
  use `--vault <arquivo>`.
- Textos da tela em português do Brasil e inglês dos EUA, lado a lado com `tr!("pt", "en")` ou
  `trf!("pt {x}", "en {x}")` (veja `src/i18n.rs`); nenhum texto de tela só num idioma. Comentários e nomes no código em
  inglês. Sem marcas nem logotipos de terceiros.
- O terminal não usa fontes instaladas no computador. Os ícones de prompts vêm de `src/fonts/`, numa família separada
  (`PROMPT_ICONS`): outras fontes embutidas têm desenhos diferentes nos mesmos códigos. As licenças dela entram no
  `THIRD-PARTY-LICENSES.txt` pelo `make.sh`. Confira com a cena `icons`.
- O idioma segue o sistema, ou o escolhido em Ajustes, que fica num arquivo pequeno fora do cofre (`language`, na pasta
  de configuração). Nos testes, use `i18n::with_lang`, nunca `i18n::set`: os testes rodam lado a lado.
- `mechanics.json` só recebe valores com origem conhecida (`source`) ou marcados com `"estimated": true`. Ele e o
  `MECHANICS.md` nunca entram no git.
- O título da janela é `MAO-SSHClient v.<versão>` em todos os sistemas (ex.: `MAO-SSHClient v.0.43.1`). O número vem do
  `Cargo.toml` sozinho; não o escreva à mão.
- Versão nova: mude `version` em `Cargo.toml`, compile para atualizar o `Cargo.lock`, registre as mudanças no
  `CHANGELOG.md` (português e inglês) e ajuste os nomes no `README.md`. O release do GitHub usa o trecho do CHANGELOG.
- `README.md`, `CHANGELOG.md` e `VAULT.md` são escritos nos dois idiomas; mude as duas partes juntas.

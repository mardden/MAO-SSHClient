# Acesso temporário assinado pelo Vault: guia do administrador

O MAO-SSHClient pode mostrar os servidores que estão no HashiCorp Vault da empresa e entrar neles sem que a pessoa
tenha nenhuma chave:

1. A pessoa entra com a conta dela no Vault.
2. O programa lista só os servidores que essa conta pode ler.
3. Ao conectar, o programa cria uma chave descartável na memória e pede ao Vault que a assine por alguns minutos.
4. O servidor confere a assinatura e deixa entrar. A chave some no fim da entrada.

Nada disso fica gravado no computador da pessoa: nem a senha, nem o token, nem a chave, nem a lista.
Só o endereço do Vault, o usuário e os caminhos abaixo ficam no cofre local.

Os nomes a seguir são os que o programa já traz preenchidos. Se usar outros, a pessoa os informa em
**Vault → Configuração**.

> **Vault preparado quando o programa se chamava Rusty SSH:** os nomes eram `secret/rusty-ssh` (servidores) e
> `rusty-ssh` (função de assinatura). Quem já tinha configurado o Vault no programa continua com esses nomes. Uma pessoa
> nova recebe os nomes novos: ou o administrador cria também `secret/mao-sshclient` e a função `mao-sshclient`, ou a
> pessoa digita os nomes antigos em **Vault → Configuração**.

## 1. Ligar a assinatura SSH no Vault

    vault secrets enable -path=ssh-client-signer ssh
    vault write ssh-client-signer/config/ca generate_signing_key=true

Crie a função que assina. Em `allowed_users` ponha **só** os usuários dos servidores que podem ser usados:

    vault write ssh-client-signer/roles/mao-sshclient - <<'EOF'
    {
      "key_type": "ca",
      "allow_user_certificates": true,
      "allowed_users": "deploy,ubuntu",
      "allowed_extensions": "permit-pty",
      "default_extensions": { "permit-pty": "" },
      "ttl": "5m",
      "max_ttl": "10m"
    }
    EOF

`permit-pty` é obrigatório: sem ele o servidor não abre um terminal.

> **Importante:** quem pode usar uma função consegue entrar em **todos** os servidores que confiam nesta autoridade
> com os usuários de `allowed_users`, mesmo nos que não aparecem na lista. Esconder um servidor da lista não o protege.
> Para separar equipes, use funções e usuários (ou `AuthorizedPrincipalsFile`) diferentes, ou um caminho de
> assinatura para cada grupo de servidores.

## 2. Preparar cada servidor, uma única vez

Copie a chave **pública** da autoridade para o servidor:

    vault read -field=public_key ssh-client-signer/config/ca > /etc/ssh/vault-ca.pub

Em `/etc/ssh/sshd_config` acrescente a linha abaixo e recarregue o serviço SSH:

    TrustedUserCAKeys /etc/ssh/vault-ca.pub

O relógio do servidor precisa estar certo, porque a assinatura vale por poucos minutos.
Mantenha outra forma de entrar até confirmar que esta funciona.

## 3. Cadastrar os servidores

Um segredo para cada servidor, em um cofre do tipo KV (versão 1 ou 2). Pastas viram pastas na lista:

    vault kv put secret/mao-sshclient/Loja/estoque host=10.0.0.5 user=deploy

| Campo        | Para que serve                                                         |
|--------------|------------------------------------------------------------------------|
| `host`       | Endereço do servidor. É o único obrigatório.                           |
| `user`       | Usuário no servidor. Sem ele, o programa pergunta.                     |
| `port`       | Porta; sem ela, 22.                                                    |
| `name`       | Nome mostrado; sem ele, o nome do segredo.                             |
| `folder`     | Pasta mostrada; sem ela, a pasta do segredo.                           |
| `role`       | Função que assina, quando não é a padrão.                              |
| `remote_dir` | Pasta em que o navegador de arquivos começa.                           |
| `notes`      | Anotação mostrada ao passar o mouse.                                   |

Não guarde senhas nem chaves nesses segredos: quem vê a lista pode lê-los.

## 4. Dar acesso às pessoas

    vault policy write mao-sshclient - <<'EOF'
    path "secret/metadata/mao-sshclient"        { capabilities = ["list"] }
    path "secret/metadata/mao-sshclient/*"      { capabilities = ["list"] }
    path "secret/data/mao-sshclient/*"          { capabilities = ["read"] }
    path "ssh-client-signer/sign/mao-sshclient" { capabilities = ["update"] }
    EOF

No KV versão 1 não há `metadata` nem `data`: use `secret/mao-sshclient` e `secret/mao-sshclient/*` com `list` e `read`.
Mantenha também a política `default`, que permite conferir, renovar e encerrar o próprio token.

Depois ligue a política às contas, no jeito de entrar que a empresa usa:

- **Usuário e senha:** `vault write auth/userpass/users/ana password=… token_policies=mao-sshclient`
- **Conta da rede (LDAP / Active Directory):** `vault write auth/ldap/groups/infra policies=mao-sshclient`
- **Navegador (OIDC):** a função precisa aceitar o endereço de retorno `http://localhost:8250/oidc/callback`
  em `allowed_redirect_uris`, também cadastrado no provedor de login.
- **Token:** qualquer token com a política.

Contas com segundo fator do próprio Vault (Login MFA) só entram pelo navegador.

## Tirar o acesso de alguém

Bloqueie a conta e encerre o que ela já tem aberto no Vault (`vault lease revoke -prefix auth/userpass/login/ana`).
A partir daí não há novas assinaturas; uma já feita vale até vencer (5 minutos, no exemplo). Terminais que já estavam
abertos continuam até serem fechados, porque o servidor só confere a assinatura na entrada.

## Conferir

O Vault registra cada assinatura na auditoria, e o servidor SSH registra quem entrou: o identificador do certificado
traz a conta usada (por exemplo, `vault-userpass-ana-…`).

`tools/real-vault.sh` testa tudo isto com um HashiCorp Vault e um OpenSSH temporários.

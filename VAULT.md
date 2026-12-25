# Acesso temporário assinado pelo Vault / Temporary access signed by Vault

[Português (Brasil)](#português-brasil) · [English (US)](#english-us)

---

## Português (Brasil)

### Guia do administrador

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
> `rusty-ssh` (função de assinatura). Quem já tinha configurado o Vault no programa, com o endereço preenchido, continua
> com esses nomes. Quem nunca configurou recebe os nomes novos, mesmo num cofre antigo: ou o administrador cria também
> `secret/mao-sshclient` e a função `mao-sshclient`, ou a pessoa digita os nomes antigos em **Vault → Configuração**.

### 1. Ligar a assinatura SSH no Vault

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

### 2. Preparar cada servidor, uma única vez

Copie a chave **pública** da autoridade para o servidor:

    vault read -field=public_key ssh-client-signer/config/ca > /etc/ssh/vault-ca.pub

Em `/etc/ssh/sshd_config` acrescente a linha abaixo e recarregue o serviço SSH:

    TrustedUserCAKeys /etc/ssh/vault-ca.pub

O relógio do servidor precisa estar certo, porque a assinatura vale por poucos minutos.
Mantenha outra forma de entrar até confirmar que esta funciona.

### 3. Cadastrar os servidores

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

### 4. Dar acesso às pessoas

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

### Tirar o acesso de alguém

Bloqueie a conta e encerre o que ela já tem aberto no Vault (`vault lease revoke -prefix auth/userpass/login/ana`).
A partir daí não há novas assinaturas; uma já feita vale até vencer (5 minutos, no exemplo). Terminais que já estavam
abertos continuam até serem fechados, porque o servidor só confere a assinatura na entrada.

### Conferir

O Vault registra cada assinatura na auditoria, e o servidor SSH registra quem entrou: o identificador do certificado
traz a conta usada (por exemplo, `vault-userpass-ana-…`).

`tools/real-vault.sh` testa tudo isto com um HashiCorp Vault e um OpenSSH temporários.

---

## English (US)

### Administrator's guide

MAO-SSHClient can show the servers kept in the company's HashiCorp Vault and sign in to them without the person
having any key:

1. The person signs in to Vault with their own account.
2. The program lists only the servers that account can read.
3. On connecting, the program creates a throwaway key in memory and asks Vault to sign it for a few minutes.
4. The server checks the signature and lets them in. The key is gone once the sign-in ends.

None of this is stored on the person's computer: not the password, the token, the key or the list.
Only the Vault address, the username and the paths below are kept in the local vault.

The names below are the ones the program fills in by default. If you use others, the person enters them in
**Vault → Configuration**.

> **Vault set up when the program was called Rusty SSH:** the names were `secret/rusty-ssh` (servers) and `rusty-ssh`
> (signing role). Anyone who had already set up Vault in the program, with its address filled in, keeps those names.
> Anyone who never set it up gets the new names, even in an old vault: either the administrator also creates
> `secret/mao-sshclient` and the role `mao-sshclient`, or the person types the old names in **Vault → Configuration**.

### 1. Turn on SSH signing in Vault

    vault secrets enable -path=ssh-client-signer ssh
    vault write ssh-client-signer/config/ca generate_signing_key=true

Create the signing role. In `allowed_users`, put **only** the users of the servers that may be used:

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

`permit-pty` is required: without it the server won't open a terminal.

> **Important:** anyone who can use a role can sign in to **every** server that trusts this authority, with the users
> in `allowed_users`, even servers that don't appear in the list. Hiding a server from the list does not protect it.
> To keep teams apart, use different roles and users (or `AuthorizedPrincipalsFile`), or a separate signing path for
> each group of servers.

### 2. Prepare each server, once

Copy the authority's **public** key to the server:

    vault read -field=public_key ssh-client-signer/config/ca > /etc/ssh/vault-ca.pub

Add the line below to `/etc/ssh/sshd_config` and reload the SSH service:

    TrustedUserCAKeys /etc/ssh/vault-ca.pub

The server's clock must be right, because the signature is valid for only a few minutes.
Keep another way in until you have confirmed this one works.

### 3. Register the servers

One secret per server, in a KV secrets engine (version 1 or 2). Folders become folders in the list:

    vault kv put secret/mao-sshclient/Store/inventory host=10.0.0.5 user=deploy

| Field        | What it is for                                                         |
|--------------|------------------------------------------------------------------------|
| `host`       | The server's address. The only one required.                           |
| `user`       | User on the server. Without it, the program asks.                      |
| `port`       | Port; without it, 22.                                                  |
| `name`       | Name shown; without it, the secret's name.                             |
| `folder`     | Folder shown; without it, the secret's folder.                         |
| `role`       | Signing role, when it isn't the default one.                           |
| `remote_dir` | Folder where the file browser starts.                                  |
| `notes`      | Note shown when hovering with the mouse.                               |

Don't keep passwords or keys in these secrets: anyone who sees the list can read them.

### 4. Give people access

    vault policy write mao-sshclient - <<'EOF'
    path "secret/metadata/mao-sshclient"        { capabilities = ["list"] }
    path "secret/metadata/mao-sshclient/*"      { capabilities = ["list"] }
    path "secret/data/mao-sshclient/*"          { capabilities = ["read"] }
    path "ssh-client-signer/sign/mao-sshclient" { capabilities = ["update"] }
    EOF

KV version 1 has no `metadata` or `data`: use `secret/mao-sshclient` and `secret/mao-sshclient/*` with `list` and
`read`. Also keep the `default` policy, which lets a token look up, renew and revoke itself.

Then attach the policy to the accounts, using the sign-in method your company uses:

- **Username and password:** `vault write auth/userpass/users/ana password=… token_policies=mao-sshclient`
- **Network account (LDAP / Active Directory):** `vault write auth/ldap/groups/infra policies=mao-sshclient`
- **Browser (OIDC):** the role must accept the redirect address `http://localhost:8250/oidc/callback` in
  `allowed_redirect_uris`, also registered with the sign-in provider.
- **Token:** any token with the policy.

Accounts with Vault's own second factor (Login MFA) can only sign in through the browser.

### Removing someone's access

Lock the account and revoke what it already has open in Vault (`vault lease revoke -prefix auth/userpass/login/ana`).
From then on there are no new signatures; one already made is valid until it expires (5 minutes, in the example).
Terminals that were already open stay open until they are closed, because the server only checks the signature at
sign-in.

### Checking

Vault records every signature in its audit log, and the SSH server records who signed in: the certificate's ID
carries the account used (for example, `vault-userpass-ana-…`).

`tools/real-vault.sh` tests all of this with a temporary HashiCorp Vault and OpenSSH.

# Vault - hashicorp

O Vault funciona como uma autoridade certificadora (CA) de SSH: ele assina a chave temporária do usuário, e os servidores aceitam qualquer certificado válido assinado por ele.

Nos exemplos, troque `ops` (perfil de acesso), `johndoe` (usuário Linux) e os endereços pelos seus.

## 1. No Vault (uma vez, como administrador)

**Conecte no Vault** via cli.

```bash
export VAULT_ADDR=https://seu.vault.com.br:8200
vault status

read -rs VAULT_TOKEN && export VAULT_TOKEN # cole o token
```

**Ative a assinatura SSH e crie a CA.** A chave privada da CA fica dentro do Vault.

```bash
vault secrets enable -path=ssh-client-signer ssh
vault write ssh-client-signer/config/ca generate_signing_key=true key_type=ed25519
```

**Crie o perfil (role)**, que define quem pode ser usado no login e por quanto tempo:

```bash
vault write ssh-client-signer/roles/cloud - <<'EOF'
{
  "key_type": "ca",
  "allow_user_certificates": true,
  "allowed_users": "johndoe",
  "default_user": "johndoe",
  "allowed_extensions": "permit-pty",
  "default_extensions": { "permit-pty": "" },
  "ttl": "5m",
  "max_ttl": "15m"
}
EOF
```

Sem `permit-pty` não há terminal interativo. Se usar túneis, inclua `permit-port-forwarding` nos dois campos de extensões.

**Cadastre a lista de servidores.** Os nomes dos campos são uma sugestão e precisam ser os que o seu programa lê.

```bash
vault secrets enable -path=servidores kv-v2
vault kv put servidores/cluster01/cluster01-node11 host=10.10.10.1 port=22 user=johndoe folder="cluster01" role=cloud
vault kv put servidores/cluster01/cluster01-node12 host=10.10.10.2 port=22 user=johndoe folder="cluster01" role=cloud
vault kv put servidores/cluster01/cluster01-node13 host=10.10.10.3 port=22 user=johndoe folder="cluster01" role=cloud
```

**Crie a política e associe ao usuário:**

```bash
vault policy write ssh-cloud - <<'EOF'
path "ssh-client-signer/sign/cloud" { capabilities = ["create", "update"] }
path "servidores/data/*"            { capabilities = ["read"] }
path "servidores/metadata/*"        { capabilities = ["list"] }
path "servidores/metadata"          { capabilities = ["list"] }
EOF

# se usuario nao existir, criar
printf 'Senha: '; read -rs PW; echo
printf %s "$PW" | vault write auth/userpass/users/SEU_USUARIO password=- token_policies="ssh-cloud" token_ttl=8h token_max_ttl=8h
unset PW

# Exemplo com userpass, para um usuário que já existe.
# Substitui a lista atual de políticas dele.
vault write auth/userpass/users/SEU_USUARIO token_policies="ssh-cloud"
```

Com LDAP ou OIDC, associe a política ao grupo.

## 2. Em cada servidor (uma vez, como root)

Mantenha uma sessão SSH aberta até terminar o teste, para não se trancar para fora.

```bash
# Baixa só a chave pública da CA; não exige login
curl -fsS https://seu.vault.com.br:8200/v1/ssh-client-signer/public_key -o /etc/ssh/trusted-user-ca-keys.pem

# Ou:
vault read -field=public_key ssh-client-signer/config/ca > /etc/ssh/trusted-user-ca-keys.pem

# sshd > v8.1
chmod 644 /etc/ssh/trusted-user-ca-keys.pem
echo 'TrustedUserCAKeys /etc/ssh/trusted-user-ca-keys.pem' > /etc/ssh/sshd_config.d/10-vault-ca.conf
sshd -t
systemctl reload sshd
sshd -T | grep -i trustedusercakeys # confirma que foi carregado

# apenas para sshd com versão < v8.2
cp -p /etc/ssh/sshd_config /etc/ssh/sshd_config.bak
sed -i '/^[[:space:]]*TrustedUserCAKeys/d' /etc/ssh/sshd_config
sed -i '1i TrustedUserCAKeys /etc/ssh/trusted-user-ca-keys.pem' /etc/ssh/sshd_config
sshd -t
# ATENÇÃO: caso ocorra erro no sshd -t retorne o backup
# cp -p /etc/ssh/sshd_config.bak /etc/ssh/sshd_config
systemctl reload sshd
sshd -T | grep -i trustedusercakeys
```

- Se o `sshd_config` não tiver um `Include` para `sshd_config.d`, coloque a linha direto nele, antes de qualquer bloco `Match`.
- O usuário `johndoe` precisa existir no servidor.
- O relógio precisa estar sincronizado (NTP), porque o certificado vale poucos minutos.

**Se houver grupos com acessos diferentes:** só com o que está acima, um certificado para `johndoe` entra em **todos** os servidores que confiam na CA e têm esse usuário. Para separar, por exemplo, produção:

```bash
mkdir -p /etc/ssh/auth_principals
echo 'prod-web' > /etc/ssh/auth_principals/deploy
echo 'AuthorizedPrincipalsFile /etc/ssh/auth_principals/%u' >> /etc/ssh/sshd_config.d/10-vault-ca.conf
sshd -t && systemctl reload ssh
```

Depois, crie um role por grupo, com `allowed_users` e `default_user` iguais a `prod-web`. O login continua sendo `johndoe@servidor`.

## 3. No MAO-SSHClient

![Tela de configuração do Vault no MAO-SSHClient, preenchida com os dados deste guia](img/vault-configuracao.png)

## 4. O acontece durante o processo de login

O **MAO-SSHClient** faz:

1. Faz login no Vault e lê a lista de servidores.
2. Gera um par de chaves ed25519 em memória.
3. Envia a chave pública para `POST /v1/ssh-client-signer/sign/ops`, com o cabeçalho `X-Vault-Token` e o corpo `{"public_key": "...", "valid_principals": "deploy"}`.
4. Recebe o certificado em `data.signed_key`.
5. Conecta usando a chave privada **e** o certificado, depois descarta ambos.

## Se der "Permission denied"

Veja o motivo no servidor com `journalctl -u ssh -n 50` (ou `-u sshd`). As causas comuns são principal diferente do esperado, certificado expirado, relógio errado ou CA não carregada.

## Antes de usar em produção

- **Chaves antigas:** depois de validar, remova-as do `authorized_keys`. Enquanto existirem, elas dão acesso sem passar pelo Vault.
- **Emergência:** mantenha um acesso alternativo bem guardado (console ou chave offline), porque sem o Vault ninguém abre novas conexões.
- **Desligamento de alguém:** desative a conta e revogue os tokens ativos. Um certificado já emitido vale até expirar, e sessões abertas não caem sozinhas.
- **Auditoria:** ative com `vault audit enable file file_path=/var/log/vault_audit.log` para registrar cada assinatura.

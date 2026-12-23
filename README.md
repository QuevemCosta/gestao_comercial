# Gestão Comercial

Aplicação desktop em **Rust** para gestão comercial no **Windows**, construída com interface nativa em **[Slint](https://slint.dev)**, servidor HTTP/SSE em **Axum** e banco de dados embarcado **SQLite (WAL)**.

Funciona tanto em **modo local autônomo** (computador único) quanto em **modo multi-usuário em rede local (Cliente/Servidor)** com autenticação, controle de acesso por perfil (RBAC), sincronização em tempo real e gerenciamento do servidor pela bandeja do sistema.

Centraliza a operação de empresas que atuam com **venda de produtos** e **locação de mesas, cadeiras e equipamentos**, incluindo controle de estoque, clientes, pedidos (WhatsApp, presencial ou outro canal), vendas, pagamentos, fluxo de caixa, entregas, entregadores, relatórios gerenciais com exportação CSV e backup/restauração.

---

## Principais Funcionalidades

- **Painel (Dashboard)**: 15 indicadores clicáveis agrupados em *Vendas do dia*, *Estoque de produtos*, *Locações* (incluindo unidades livres no momento, valores recebidos e a receber) e *Logística e entregas*.
- **Produtos e Categorias**: cadastro completo com SKU normalizado em maiúsculas, preços de compra e venda em centavos (`Money`), estoque mínimo, unidade de medida, ativação/desativação lógica e busca parcial sem diferenciação de acentos ou maiúsculas (`search_key`).
- **Controle de Estoque**: entradas, saídas e ajustes por contagem física com histórico imutável de movimentações, alertas de estoque baixo/zerado e bloqueio contra saldo negativo.
- **Clientes**: pessoa física ou jurídica, validação de dígitos verificadores de CPF/CNPJ, normalização de telefone/WhatsApp, endereço estruturado e busca por nome (sem acento), documento ou telefone.
- **Pedidos**: rascunhos editáveis com origem (*WhatsApp*, *Presencial*, *Outro*), modalidade (*Entrega* ou *Retirada*), descontos por item e no pedido, e confirmação atômica em venda.
- **Vendas e Pagamentos**: numeração sequencial anual (`V-AAAA-NNNN`), baixa automática de estoque na confirmação, estorno automático de estoque no cancelamento, separação entre estado operacional e financeiro, e suporte a pagamentos parciais ou integrais em *Dinheiro*, *PIX*, *Cartão de crédito* e *Cartão de débito* (com lançamento automático no Fluxo de Caixa).
- **Fluxo de Caixa**: gestão de contas financeiras (*Caixa*, *Banco*, *PIX*) com saldo inicial e saldo atual, categorias de receita e despesa pré-cadastradas e personalizáveis, lançamentos imutáveis de entrada, saída e transferência (dois movimentos vinculados), integração automática com pagamentos de vendas e locações, extrato filtrável com exportação CSV, resumo por dia/semana/mês e projeção simples com valores a receber.
- **Locações e Itens de Locação**: numeração anual (`L-AAAA-NNNN`), controle de disponibilidade por intervalo `[retirada, devolução)` (locações ativas atrasadas mantêm os itens comprometidos até a devolução), devoluções parciais ou totais com registro de itens devolvidos, danificados e perdidos, entradas/baixas auditadas do acervo, pagamentos próprios e **impressão do Termo de Responsabilidade de Locação** em formato A4 para assinatura do cliente (detalhes dos itens, período, compromisso de devolução nas mesmas condições e ciência de ressarcimento em caso de danos ou extravio).
- **Entregas e Entregadores**: cadastro de entregadores (com CPF opcional validado), criação de entregas a partir de pedidos confirmados, agendamento e reagendamento com histórico imutável, atribuição/reatribuição de entregadores com histórico, agenda diária e semanal, painel com 9 indicadores logísticos e integração com cancelamento de vendas.
- **Multi-Usuário, Segurança e Concorrência**:
  - Autenticação com senha protegida por **Argon2** e sessões por token Bearer (hash SHA-256 no banco).
  - Controle de acesso por perfil (**RBAC**): *Administrador*, *Gerente* e *Operador*.
  - Gerenciamento de usuários na tela de Configurações (exclusivo para Administradores).
  - Controle de concorrência otimista (`version`) e idempotência (`Idempotency-Key`) em operações críticas de escrita.
  - Sincronização em tempo real entre terminais via **SSE** (`GET /api/v1/events`) e **aviso persistente na interface** caso o servidor fique offline, com reconexão automática.
- **Servidor na Bandeja do Sistema**: na versão release, `gestao_servidor.exe` inicia sem janela de console, exibindo um ícone na bandeja do Windows com status em tempo real e menu para **Parar/Iniciar**, **Reiniciar**, **Realizar backup**, **Abrir pasta de backups** e **Sair**.
- **Relatórios Gerenciais (12 relatórios + CSV)**: consultas por período ou situação atual com exportação em CSV UTF-8 com BOM e separador `;` (pronto para abrir no Excel em português).
- **Configurações e Continuidade**: visualização dos caminhos ativos e versão do esquema do banco, backup manual, backup automático diário e restauração segura na inicialização.
- **Emitente**: cadastro da empresa (Pessoa Jurídica com CNPJ validado, IE/IM) ou profissional autônomo (Pessoa Física com CPF validado), endereço, contatos, logo (incorporada nos recibos de venda e termos de responsabilidade), responsável e campos fiscais opcionais (regime tributário, CNAE, certificado digital A1 e CSC NFC-e).

---

## Requisitos (Usuário Final)

- **Sistema operacional**: Windows 10 ou 11 (64 bits).
- **Dependências externas**: nenhuma pré-instalação manual necessária. O SQLite (compilado com `rusqlite` `bundled`), o servidor Axum e a interface gráfica Slint estão embutidos nos executáveis, e o instalador verifica/instala automaticamente o **Microsoft Visual C++ Redistributable (x64)** caso ainda não esteja presente na máquina.

---

## Instalação e Modos de Operação

### Opção 1 — Instalador Windows (recomendada)

Execute `GestaoComercial-Setup-1.0.0.exe` (gerado a partir de `installer/gestao_comercial.iss`, com privilégios de administrador) e escolha o modo adequado:

1. **PC Principal (Servidor da Loja + Terminal)**:
   - Instala `gestao_comercial.exe` e `gestao_servidor.exe` em `C:\GestaoComercial`.
   - Cria a pasta `C:\GestaoComercial\Dados` com permissão `users-modify`.
   - Libera a porta TCP `8080` no Firewall do Windows (rede privada) e opcionalmente configura o servidor para iniciar automaticamente com o Windows.
   - Gera `terminal.conf` apontando o cliente local para `http://127.0.0.1:8080`.
2. **Terminal Adicional (Rede Local)**:
   - Instala apenas o cliente `gestao_comercial.exe`.
   - Solicita o endereço do PC Principal (ex.: `http://192.168.0.10:8080`) e grava em `terminal.conf`.
3. **Computador Único (Modo Local sem Servidor)**:
   - Instala apenas `gestao_comercial.exe` operando diretamente sobre o banco SQLite local.

Na desinstalação, a pasta `Dados` é preservada para evitar perda de banco e backups.

### Opção 2 — Execução portátil e descoberta do servidor

O cliente `gestao_comercial.exe` decide automaticamente entre modo multi-usuário e modo local nesta ordem de prioridade (`crates/client/src/terminal_config.rs`):

1. Variável de ambiente `GESTAO_SERVER_URL` (ex.: `http://192.168.0.10:8080`).
2. Arquivo `terminal.conf` na mesma pasta do executável contendo `server_url=http://...`.
3. Ausência de ambos: abre em **modo local autônomo**.

---

## Servidor da Loja (`gestao_servidor.exe`)

### Bandeja do sistema (System Tray)

Na versão release, o servidor inicia silenciosamente sem abrir janela de console e permanece acessível pelo ícone na bandeja do Windows:

- **Status em tempo real**: tooltip e item superior indicam `● Servidor ativo (porta 8080)`, `○ Servidor parado`, `Reiniciando servidor...` ou erro de inicialização.
- **Realizar backup**: gera um snapshot consistente (`VACUUM INTO`) mesmo com terminais conectados (ou com o servidor parado) e exibe confirmação com o arquivo criado.
- **Parar servidor / Iniciar servidor**: encerra graciosamente as conexões HTTP/SSE e libera a porta, permitindo religar o servidor a qualquer momento.
- **Reiniciar servidor**: para graciosamente, aplica eventual restauração pendente (`.restaurar`) e reinicia na mesma porta.
- **Abrir pasta de backups**: abre diretamente o diretório de backups no Windows Explorer.
- **Sair**: encerra o servidor com segurança e remove o ícone da bandeja.

### Variáveis de ambiente e acesso inicial

| Variável | Padrão | Descrição |
|---|---|---|
| `GESTAO_SERVER_BIND` | `0.0.0.0:8080` | Endereço e porta de escuta HTTP/SSE |
| `GESTAO_ADMIN_USER` | `admin` | Usuário administrador criado no primeiro boot |
| `GESTAO_ADMIN_PASSWORD` | `admin123` | Senha inicial do administrador (altere após o primeiro acesso) |
| `GESTAO_SERVER_HEADLESS` | *(desativado)* | Defina `1` ou `true` (ou passe `--headless`) para rodar sem ícone na bandeja |

### Perfis de acesso (RBAC)

- **Administrador (`admin`)**: acesso total, incluindo gestão de usuários e backups administrativos.
- **Gerente (`manager`)**: operações comerciais/logísticas, cancelamento de vendas, fluxo de caixa e relatórios gerenciais.
- **Operador (`operator`)**: operações diárias de atendimento, produtos/estoque, clientes, pedidos, vendas, pagamentos, locações e entregas.

### Comportamento do cliente quando o servidor cai

Quando o cliente está conectado em modo multi-usuário e o servidor para ou perde comunicação:
- Um banner persistente **⚠ Servidor offline** aparece no topo da janela (e o cartão do usuário na barra lateral muda para `● Servidor offline`).
- O cliente tenta reconectar automaticamente a cada 2–5 segundos.
- Assim que o servidor volta a responder, o banner desaparece automaticamente, o status é atualizado (`Reconectado às HH:MM:SS`) e os dados da tela ativa são recarregados.

---

## Armazenamento de Dados

Na inicialização, a pasta de dados é resolvida nesta ordem de prioridade (`crates/core/src/infrastructure/config.rs`):

1. **`<pasta_do_executavel>\Dados`** (ex.: `C:\GestaoComercial\Dados`), sempre que a pasta puder ser criada e gravada.
2. **Fallback**: `%LOCALAPPDATA%\GestaoComercial\data` (ou `.\dados` caso o diretório local do usuário não esteja disponível).

> **Migração automática de instalações antigas**: se o banco ainda não existir na pasta atual, mas existir em `%LOCALAPPDATA%\GestaoComercial\data\gestao_comercial.db`, o sistema copia automaticamente o arquivo `.db` (e eventuais `-wal` e `-shm`) na inicialização, mantendo a cópia antiga intacta.

Dentro da pasta de dados ativa (`<DADOS>`), são mantidos os seguintes arquivos:

| Conteúdo | Local |
|---|---|
| Banco de dados SQLite (WAL) | `<DADOS>\gestao_comercial.db` |
| Logs diários | `<DADOS>\logs\gestao_comercial.log.AAAA-MM-DD` |
| Backups (manuais e automáticos) | `<DADOS>\backups\` |
| Exportações de relatórios (CSV) | `<DADOS>\exportacoes\` |
| Recibos de venda e termos de locação (HTML) | `<DADOS>\recibos\` e `<DADOS>\termos\` |

---

## Backup, Restauração e Logs

### Backup automático diário
- Na inicialização (do servidor no modo multi-usuário, ou do cliente no modo local), é criado automaticamente um backup consistente (`VACUUM INTO`) com o nome `auto-AAAAMMDD-HHMMSS.db`, caso ainda não exista um backup automático do dia.
- Cada backup automático passa por verificação de integridade (`PRAGMA integrity_check`) e validação de versão do esquema.
- Política de retenção: o sistema mantém os **30 backups automáticos mais recentes** e remove apenas automáticos excedentes — backups manuais nunca são apagados automaticamente.

### Backup manual
- **Pela bandeja do servidor**: clique com o botão direito no ícone do servidor → **Realizar backup**.
- **Pela tela Configurações** (modo local): clique em **Criar backup agora**.
- **Pela API (Admin)**: `POST /api/v1/admin/backups`.
- Gera o arquivo `backup-AAAAMMDD-HHMMSS.db` em `<DADOS>\backups\`. Recomenda-se guardar cópias externas (pendrive ou nuvem).

### Restauração segura em duas etapas
1. Prepare a restauração (na tela **Configurações** em modo local, ou copiando um backup validado para `<DADOS>\gestao_comercial.db.restaurar`).
2. Reinicie o aplicativo (ou clique em **Reiniciar servidor** na bandeja do sistema).

A substituição ocorre somente na inicialização, antes de o banco ser aberto. O banco anterior (e seus arquivos `-wal`/`-shm`, se existirem) é preservado na mesma pasta com o nome `gestao_comercial.antes-restauracao-AAAAMMDD-HHMMSS.db`. Se a restauração falhar, o erro é registrado no log e o sistema continua utilizando o banco atual.

### Logs
Os logs operacionais e erros críticos (incluindo hook de pânico) são gravados com rotação diária em `<DADOS>\logs\` no nível `INFO`. Em caso de falha, envie o arquivo do dia para diagnóstico.

---

## Telas e Relatórios

### Navegação (18 telas)
- **Início**: Painel.
- **Comercial**: Pedidos, Vendas, Pagamentos, Clientes.
- **Fluxo de Caixa**: Fluxo de Caixa (extrato, resumo e lançamentos), Contas, Categorias fin.
- **Estoque**: Produtos, Categorias, Estoque.
- **Locações**: Locações, Itens de locação.
- **Logística**: Entregas, Entregadores.
- **Sistema**: Emitente, Relatórios, Configurações (inclui gestão de usuários no modo multi-usuário para Admin).

### Relatórios disponíveis (12 tipos)

| Relatório | Usa período? | Prefixo CSV |
|---|---|---|
| Faturamento e recebimentos | Sim | `relatorio-faturamento-` |
| Vendas por período | Sim | `relatorio-vendas-periodo-` |
| Vendas por cliente | Sim | `relatorio-vendas-cliente-` |
| Produtos mais vendidos | Sim | `relatorio-produtos-mais-vendidos-` |
| Pagamentos recebidos | Sim | `relatorio-pagamentos-` |
| Valores pendentes (situação atual) | Não | `relatorio-pendencias-` |
| Locações no período | Sim | `relatorio-locacoes-periodo-` |
| Locações atrasadas (situação atual) | Não | `relatorio-locacoes-atrasadas-` |
| Entregas realizadas no período | Sim | `relatorio-entregas-realizadas-` |
| Entregas por entregador | Sim | `relatorio-entregas-entregador-` |
| Posição do estoque (situação atual) | Não | `relatorio-posicao-estoque-` |
| Movimentações de estoque no período | Sim | `relatorio-movimentacoes-estoque-` |

Quando as datas **De** / **Até** (`dd/mm/aaaa`) são deixadas em branco, o sistema assume do **1º dia do mês atual até hoje**.

---

## Desenvolvimento

### Pré-requisitos
- **Rust** (Edition 2021, via `rustup`).
- **Visual Studio Build Tools** com o componente *"Desenvolvimento para desktop com C++"* (necessário no Windows para compilar o backend Slint e o SQLite embarcado).
- *(Opcional, para gerar o instalador)* **[Inno Setup](https://jrsoftware.org/isinfo.php)** 6+.

### Comandos Cargo

```bash
cargo build --workspace                     # compila todos os crates em debug
cargo test --workspace                      # executa toda a suíte de testes (core, server, client)
cargo clippy --workspace --all-targets      # análise estática
cargo run -p gestao-comercial-server        # executa o servidor em modo debug (com console + bandeja)
cargo run -p gestao_comercial               # executa o cliente desktop em modo debug
cargo build --release --workspace           # gera gestao_comercial.exe e gestao_servidor.exe (LTO + strip + ícone)
```

### Geração do instalador Windows

1. Compile os binários de release: `cargo build --release --workspace`.
2. Compile `installer/gestao_comercial.iss` com o Inno Setup (`iscc installer\gestao_comercial.iss`).
3. O instalador será gerado em `dist\GestaoComercial-Setup-1.0.0.exe`.

### Estrutura do Projeto (Cargo Workspace)

```text
gestao_comercial/
├── Cargo.toml                     # Workspace (4 crates), dependências compartilhadas e perfil release
├── assets/
│   └── icon.ico                   # Ícone dos executáveis, bandeja do sistema e instalador
├── installer/
│   ├── gestao_comercial.iss       # Script Inno Setup (modos Servidor+Terminal, Terminal e Local)
│   └── redist/
│       └── vc_redist.x64.exe      # Runtime Visual C++ (x64) instalado silenciosamente se ausente
├── migrations/                    # Esquema SQLite versionado (001 a 008)
├── ui/
│   ├── components.slint           # Structs compartilhadas, tema e componentes reutilizáveis (incl. Sidebar e banners)
│   ├── app.slint                  # Shell da janela principal (MainWindow), roteamento de telas e reexportação do LoginWindow
│   └── views/                     # Uma tela Slint por arquivo (dashboard, orders, sales, payments, customers, cash_flow, products, stock, rentals, rental_items, deliveries, deliverers, reports, settings, login)
├── crates/
│   ├── protocol/                  # DTOs compartilhados, Role (RBAC) e eventos SSE (ServerEvent)
│   ├── core/                      # Núcleo de negócio (#![deny(unsafe_code)]): domain, application, infrastructure
│   ├── server/                    # Binário gestao_servidor (Axum, auth, idempotência, SSE, bandeja do sistema)
│   └── client/                    # Binário gestao_comercial (Slint UI, login, ApiClient/SSE, controladores)
└── docs/
    └── ARQUITETURA.md             # Documentação técnica detalhada (workspace, API, regras, banco e testes)
```

### Migrações de Banco de Dados

O esquema usa `PRAGMA user_version` (atualmente na **versão 9**, arquivos `001` a `009` em `migrations/`).

- **Nunca edite migrações já aplicadas.**
- Toda evolução de esquema deve ser adicionada em um novo arquivo `.sql` numerado sequencialmente e registrada no slice `MIGRATIONS` em `crates/core/src/infrastructure/migrations.rs`.
- A aplicação recusa abrir bancos com `user_version` superior ao suportado pela build (`StorageError::SchemaTooNew`).

### Documentação Técnica

Para detalhes sobre o workspace multi-crate, arquitetura em camadas, entidades, invariantes de negócio, máquinas de estado, API HTTP/SSE, modelo relacional SQLite, triggers de imutabilidade, bandeja do servidor e estratégia de testes, consulte [docs/ARQUITETURA.md](docs/ARQUITETURA.md).

---

## Licença e Atribuições

- Este projeto está licenciado sob a **Licença MIT** — consulte [LICENSE](LICENSE).
- A interface gráfica é construída com **[Slint](https://slint.dev)** e exibe o componente de atribuição `AboutSlint` na tela inicial, conforme os termos de licença vigentes da Slint.

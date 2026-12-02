# Gestão Comercial

Aplicação desktop em **Rust** para gestão comercial local e offline no **Windows**, construída com interface nativa em **[Slint](https://slint.dev)** e banco de dados embarcado **SQLite**.

Centraliza a operação de empresas que atuam com **venda de produtos** e **locação de mesas, cadeiras e equipamentos**, incluindo controle de estoque, clientes, pedidos (WhatsApp, presencial ou outro canal), vendas, pagamentos, entregas, entregadores, relatórios gerenciais com exportação CSV e backup/restauração local.

---

## Principais Funcionalidades

- **Painel (Dashboard)**: 15 indicadores clicáveis agrupados em *Vendas do dia*, *Estoque de produtos*, *Locações* (incluindo unidades livres no momento, valores recebidos e a receber) e *Logística e entregas*.
- **Produtos e Categorias**: cadastro completo com SKU normalizado em maiúsculas, preços de compra e venda em centavos (`Money`), estoque mínimo, unidade de medida, ativação/desativação lógica e busca parcial sem diferenciação de acentos ou maiúsculas (`search_key`).
- **Controle de Estoque**: entradas, saídas e ajustes por contagem física com histórico imutável de movimentações, alertas de estoque baixo/zerado e bloqueio contra saldo negativo.
- **Clientes**: pessoa física ou jurídica, validação de dígitos verificadores de CPF/CNPJ, normalização de telefone/WhatsApp, endereço estruturado e busca por nome (sem acento), documento ou telefone.
- **Pedidos**: rascunhos editáveis com origem (*WhatsApp*, *Presencial*, *Outro*), modalidade (*Entrega* ou *Retirada*), descontos por item e no pedido, e confirmação atômica em venda.
- **Vendas e Pagamentos**: numeração sequencial anual (`V-AAAA-NNNN`), baixa automática de estoque na confirmação, estorno automático de estoque no cancelamento, separação entre estado operacional e financeiro, e suporte a pagamentos parciais ou integrais em *Dinheiro*, *PIX*, *Cartão de crédito* e *Cartão de débito* (com lançamento automático no Fluxo de Caixa).
- **Fluxo de Caixa (MVP)**: gestão de contas financeiras (*Caixa*, *Banco*, *PIX*) com saldo inicial e saldo atual, categorias de receita e despesa pré-cadastradas e personalizáveis, lançamentos imutáveis de entrada, saída e transferência (dois movimentos vinculados), integração automática com pagamentos de vendas e locações, extrato filtrável com exportação CSV, resumo por dia/semana/mês e projeção simples com valores a receber.
- **Locações e Itens de Locação**: numeração anual (`L-AAAA-NNNN`), controle de disponibilidade por intervalo `[retirada, devolução)` (locações ativas atrasadas mantêm os itens comprometidos até a devolução), devoluções parciais ou totais com registro de itens devolvidos, danificados e perdidos, entradas/baixas auditadas do acervo e pagamentos próprios.
- **Entregas e Entregadores**: cadastro de entregadores (com CPF opcional validado), criação de entregas a partir de pedidos confirmados, agendamento e reagendamento com histórico imutável, atribuição/reatribuição de entregadores com histórico, agenda diária e semanal, painel com 9 indicadores logísticos e integração com cancelamento de vendas.
- **Relatórios Gerenciais (12 relatórios + CSV)**: consultas por período ou situação atual com exportação em CSV UTF-8 com BOM e separador `;` (pronto para abrir no Excel em português).
- **Configurações e Continuidade**: visualização dos caminhos ativos e versão do esquema do banco, backup manual, backup automático diário e restauração segura na inicialização.

---

## Requisitos (Usuário Final)

- **Sistema operacional**: Windows 10 ou 11 (64 bits).
- **Dependências externas**: nenhuma. O SQLite (compilado com `rusqlite` `bundled`) e a interface gráfica Slint estão embutidos no executável.

---

## Instalação

### Opção 1 — Instalador Windows (recomendada)

1. Execute o instalador `GestaoComercial-Setup-1.0.0.exe` (gerado a partir de `installer/gestao_comercial.iss`, com privilégios de administrador).
2. O aplicativo será instalado por padrão em `C:\GestaoComercial`, com a subpasta `C:\GestaoComercial\Dados` configurada com permissão de escrita para usuários locais (`users-modify`).
3. Opcionalmente, marque a criação de atalho na área de trabalho.
4. Na desinstalação, a pasta `Dados` é preservada para evitar perda de dados.

### Opção 2 — Execução portátil

1. Copie `gestao_comercial.exe` para uma pasta com permissão de escrita (por exemplo, `C:\GestaoComercial`).
2. Dê dois cliques no executável para iniciar o sistema.

---

## Armazenamento de Dados

Na inicialização, a aplicação escolhe a pasta de dados nesta ordem de prioridade (`src/infrastructure/config.rs`):

1. **`<pasta_do_executavel>\Dados`** (ex.: `C:\GestaoComercial\Dados`), sempre que a pasta puder ser criada e gravada.
2. **Fallback**: `%LOCALAPPDATA%\GestaoComercial\data` (ou `.\dados` caso o diretório local do usuário não esteja disponível).

> **Migração automática de instalações antigas**: se o banco ainda não existir na pasta atual, mas existir em `%LOCALAPPDATA%\GestaoComercial\data\gestao_comercial.db`, o sistema copia automaticamente o arquivo `.db` (e eventuais `-wal` e `-shm`) na inicialização, mantendo a cópia antiga intacta.

Dentro da pasta de dados ativa (`<DADOS>`), são mantidos os seguintes arquivos:

| Conteúdo | Local |
|---|---|
| Banco de dados SQLite | `<DADOS>\gestao_comercial.db` |
| Logs diários | `<DADOS>\logs\gestao_comercial.log.AAAA-MM-DD` |
| Backups (manuais e automáticos) | `<DADOS>\backups\` |
| Exportações de relatórios (CSV) | `<DADOS>\exportacoes\` |

Todos os caminhos em uso e a versão atual do esquema aparecem na tela **Configurações**.

---

## Backup, Restauração e Logs

### Backup automático diário
- Ao abrir o sistema, é criado automaticamente um backup consistente (`VACUUM INTO`) com o nome `auto-AAAAMMDD-HHMMSS.db`, caso ainda não exista um backup automático do dia.
- Cada backup automático passa por verificação de integridade (`PRAGMA integrity_check`) e validação de versão do esquema.
- Política de retenção: o sistema mantém os **30 backups automáticos mais recentes** e remove apenas automáticos excedentes — backups manuais nunca são apagados automaticamente.

### Backup manual
1. Abra a tela **Configurações**.
2. Clique em **Criar backup agora**.
3. Será gerado o arquivo `backup-AAAAMMDD-HHMMSS.db` em `<DADOS>\backups\`. Recomenda-se guardar cópias externas (pendrive ou nuvem).

### Restauração segura em duas etapas
1. Abra **Configurações** e selecione o backup na lista.
2. Marque **Entendo que os dados atuais serão substituídos**.
3. Clique em **Preparar restauração** — o backup é validado (`integrity_check` e `user_version`) e copiado para `<DADOS>\gestao_comercial.db.restaurar`.
4. Feche e abra o sistema novamente.

A substituição ocorre somente na inicialização, antes de o banco ser aberto. O banco anterior (e seus arquivos `-wal`/`-shm`, se existirem) é preservado na mesma pasta com o nome `gestao_comercial.antes-restauracao-AAAAMMDD-HHMMSS.db`. Se a restauração falhar, o erro é registrado no log e o sistema continua utilizando o banco atual.

### Logs
Os logs operacionais e erros críticos (incluindo hook de pânico) são gravados com rotação diária em `<DADOS>\logs\` no nível `INFO`. Em caso de falha, envie o arquivo do dia para diagnóstico.

---

## Telas e Relatórios

### Navegação (17 telas)
- **Início**: Painel.
- **Comercial**: Pedidos, Vendas, Pagamentos, Clientes.
- **Fluxo de Caixa**: Fluxo de Caixa (extrato, resumo e lançamentos), Contas, Categorias fin.
- **Estoque**: Produtos, Categorias, Estoque.
- **Locações**: Locações, Itens de locação.
- **Logística**: Entregas, Entregadores.
- **Sistema**: Relatórios, Configurações.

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
cargo build                # compilação de desenvolvimento
cargo test                 # executa testes unitários e de integração
cargo clippy --all-targets # análise estática
cargo run                  # executa a aplicação em modo de desenvolvimento
cargo build --release      # gera target\release\gestao_comercial.exe (LTO + strip + ícone)
```

### Geração do instalador Windows

1. Compile o binário de release: `cargo build --release` (o `build.rs` compila `ui/app.slint` e embute `assets/icon.ico` via `winres`).
2. Compile `installer/gestao_comercial.iss` com o Inno Setup (`iscc installer\gestao_comercial.iss`).
3. O instalador será gerado em `dist\GestaoComercial-Setup-1.0.0.exe`.

### Estrutura do Projeto

```text
gestao_comercial/
├── Cargo.toml                 # Manifesto, dependências e perfil release (LTO + strip)
├── build.rs                   # Compilação do ui/app.slint e incorporação de assets/icon.ico
├── assets/
│   └── icon.ico               # Ícone do executável e do instalador
├── installer/
│   └── gestao_comercial.iss   # Script Inno Setup para empacotamento Windows x64
├── migrations/                # Esquema SQLite versionado (001 a 007)
├── ui/
│   ├── components.slint       # Structs compartilhadas, tema e componentes reutilizáveis Slint
│   └── app.slint              # Janela principal (MainWindow) e 14 telas da aplicação
├── src/
│   ├── main.rs                # Bootstrap: config, logs, migração legada, restore, backup diário, UI
│   ├── lib.rs                 # Raiz da biblioteca (#![deny(unsafe_code)])
│   ├── domain/                # Entidades, objetos de valor, regras de negócio e traits de repositório
│   ├── application/           # Casos de uso, Clock injetável e contratos UnitOfWork/Transactor
│   ├── infrastructure/        # SQLite (rusqlite), repositórios, migrações, backup, config e logs
│   └── presentation/          # Controladores, formatadores e binding com a janela Slint
├── tests/                     # 10 suítes de testes de integração com SQLite em memória
└── docs/
    └── ARQUITETURA.md         # Documentação técnica detalhada (arquitetura, regras e banco)
```

### Migrações de Banco de Dados

O esquema usa `PRAGMA user_version` (atualmente na **versão 7**, arquivos `001` a `007` em `migrations/`).

- **Nunca edite migrações já aplicadas.**
- Toda evolução de esquema deve ser adicionada em um novo arquivo `.sql` numerado sequencialmente e registrada no slice `MIGRATIONS` em `src/infrastructure/migrations.rs`.
- A aplicação recusa abrir bancos com `user_version` superior ao suportado pela build (`StorageError::SchemaTooNew`).

### Documentação Técnica

Para detalhes sobre a arquitetura em camadas, entidades, invariantes de negócio, máquinas de estado, modelo relacional SQLite, triggers de imutabilidade e estratégia de testes, consulte [docs/ARQUITETURA.md](docs/ARQUITETURA.md).

---

## Licença e Atribuições

- Este projeto está licenciado sob a **Licença MIT** — consulte [LICENSE](LICENSE).
- A interface gráfica é construída com **[Slint](https://slint.dev)** e exibe o componente de atribuição `AboutSlint` na tela inicial, conforme os termos de licença vigentes da Slint.

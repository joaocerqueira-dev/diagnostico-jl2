<p align="center">
  <img src="assets/logo.png" alt="JL2 Solutions" width="420">
</p>

<h3 align="center">Ficha Técnica · Diagnóstico do PC</h3>
<p align="center">Tecnologia. Suporte. Confiança.</p>

---

Programa para Windows que, ao ser aberto, analisa o computador e monta uma **ficha técnica completa**. Ele também verifica a **saúde dos discos** e faz um **teste de desempenho** que acompanha a temperatura do processador. É um único arquivo `.exe`, sem instalação: dá para levar num pendrive e usar em qualquer PC com Windows 10 ou 11.

## Funcionalidades

### Ficha técnica
- **Sistema:** nome do computador, fabricante e modelo.
- **Windows:** edição, versão, build, arquitetura, ativação, data de instalação e último boot.
- **Processador:** modelo, núcleos, threads e frequência.
- **Memória RAM:** total instalado, tipo, velocidade, **capacidade máxima suportada** pela placa-mãe e pentes por slot.
- **Placa-mãe e BIOS:** fabricante, modelo e versão.
- **Discos:** SSD, HD ou NVMe, com capacidade e partições.
- **Placa de vídeo e rede.**
- **Salvar PDF:** gera uma ficha formatada e pergunta onde salvar (janela "Salvar como" do Windows).
- **Etiqueta QR:** gera a etiqueta da JL2 (logo, divisória e QR code) em PNG pronta para imprimir. O QR code abre **o mesmo PDF** do "Salvar PDF". Para funcionar em qualquer celular, o PDF é enviado para a pasta **JL2-Fichas** do Google Drive ou OneDrive conectado na aba Backup, com um link público. Sem uma conta conectada, o programa explica como conectar.
- **Copiar:** copia a ficha como texto.

### Saúde do disco
- Setores realocados, pendentes e incorrigíveis, além de erros de leitura e escrita (SMART).
- Desgaste e vida útil do SSD, temperatura e horas ligado.
- Verificação do sistema de arquivos de cada unidade.
- Cada disco recebe um veredito: **Boa**, **Atenção** ou **Ruim**.
- Teste de velocidade de leitura e escrita da unidade escolhida, com um arquivo temporário de 1 GiB apagado no fim.

### Desempenho
- Teste de estresse do processador de 1, 3 ou 10 minutos, com uma pontuação para 1 núcleo e outra para todos os núcleos.
- Gráfico da temperatura e do uso ao longo do teste, com a **temperatura máxima** atingida e se o desempenho caiu até o fim.
- Parada automática se a temperatura chegar a 100 °C.

### Otimização (Windows 10 e 11)
- Ajustes seguros, separados por categoria e marcados um a um:
  - **Limpeza:** arquivos temporários, cache do Windows Update e Prefetch.
  - **Inicialização e serviços:** apps não essenciais ao ligar o PC, telemetria e serviços pouco usados.
  - **Energia e visual:** planos Alto desempenho e Desempenho máximo, e efeitos visuais.
  - **Rede e sistema:** limpeza do cache de DNS e menus mais rápidos.
- Botões **Recomendadas** e **Selecionar tudo**.
- Cria um **ponto de restauração** antes de aplicar, para dar para desfazer tudo.
- Mostra o progresso e um registro do que foi feito em cada passo.

### Pendrive bootável
- **Windows 10/11:** abre a página oficial da Microsoft para baixar a ISO e depois grava a ISO escolhida.
- **Ubuntu, Linux Mint e Debian:** baixa a versão mais recente do site oficial, com barra de progresso, botão de cancelar e conferência do SHA-256.
- Lista apenas pendrives; o disco do Windows nunca aparece. HDs e SSDs externos ficam ocultos (o programa diz quantos) e só aparecem, com um selo de aviso, ao marcar **Mostrar também HDs e SSDs externos**. Use essa opção se o seu pendrive não estiver na lista: alguns se identificam como disco fixo.
- Antes de apagar, pede uma **confirmação explícita**.
- Não grava enquanto um backup (em disco, pendrive ou nuvem) estiver em andamento, e o backup não começa durante uma gravação. Baixar a ISO continua liberado.
- Fechar o programa no meio de uma gravação ou de um backup pede confirmação; depois ele espera o trabalho parar antes de fechar.
- Etapas visíveis: Baixar ISO → Formatar pendrive → Gravar arquivos → Concluído.
- Grava em **UEFI + Legacy (MBR)** ou **só UEFI (GPT)**.

### Backup antes de formatar
- Encontra sozinho Área de Trabalho, Documentos, Downloads, Imagens, Vídeos e Músicas (mesmo se estiverem no OneDrive ou em outro disco) e permite **adicionar outras pastas**.
- Mostra o tamanho e a quantidade de arquivos antes de começar.
- **Disco ou pendrive:** cópia direta em pasta ou um único **.zip**; confere o espaço livre e avisa se o destino estiver no disco do Windows.
- **Nuvem:** OneDrive, Google Drive ou S3 (AWS, Backblaze, Wasabi, R2) através do **rclone** oficial, baixado e conferido pelo SHA-256. O login é feito no navegador; nenhuma senha fica no programa. Tenta de novo sozinho se a internet cair.
- **Google Drive com app próprio:** se o Google responder `403 rate_limit_exceeded`, use um Client ID/secret seu em **Avançado · credenciais OAuth próprias**, nas variáveis `GOOGLE_DRIVE_CLIENT_ID` / `GOOGLE_DRIVE_CLIENT_SECRET` ou num `.env` ao lado do programa (veja `.env.example`). O `.env` não vai para o GitHub.
- Progresso com arquivo atual, %, velocidade, tempo decorrido e tempo restante, e botão **Cancelar**.
- Arquivos em uso ou sem permissão são pulados e listados no **relatório final**, que também é salvo junto com o backup e diz de onde veio cada pasta.
- Cada backup tem nome próprio, com data e hora: um backup novo **nunca grava em cima** de outro.

### Visual
- Design system JL2 Solutions: tema escuro e claro, fonte Space Grotesk e ícones coolicons.

## Como gerar o programa (Windows)

1. Baixe este repositório: botão **Code → Download ZIP**, depois extraia a pasta.
2. Dê dois cliques em **`COMPILAR-NO-WINDOWS.bat`**. Se o compilador (Rust e Build Tools da Microsoft) não estiver instalado, o script instala sozinho; a primeira vez leva alguns minutos.
3. Ao terminar, o arquivo **`Ficha Tecnica.exe`** aparece na pasta.

Quem já tem o Rust instalado pode compilar direto:

```bash
cargo build --release
```

### Versão para Windows 7

1. Num PC com **Windows 10 ou 11**, dê dois cliques em **`COMPILAR-WINDOWS-7.bat`**. Ele usa a versão *nightly* do Rust, a única que ainda gera programas para o Windows 7.
2. Saem duas pastas, **`Windows 7 (64 bits)`** e **`Windows 7 (32 bits)`**, cada uma com o `Ficha Tecnica.exe` e um **`combase.dll`**. Copie a pasta inteira para o PC com Windows 7, porque o `combase.dll` precisa ficar junto do `.exe`. Esse arquivo só existe a partir do Windows 8, então o projeto gera uma versão compatível própria (em `compat/combase`). Não use um `combase.dll` baixado da internet ou tirado de outro Windows: ele não funciona no Windows 7 e pode trazer vírus.
3. No Windows 7 precisam estar instalados o **Service Pack 1**, o **.NET Framework 4.5.2** ou mais novo e o **Windows Management Framework 5.1**. Se faltar o WMF 5.1, o programa mostra o aviso com o link. O driver de vídeo também precisa estar instalado, porque a tela usa OpenGL.

O que muda no Windows 7, que não tem alguns comandos do Windows 8 em diante:
- **Discos:** o tipo SSD/HD só é deduzido pelo nome do modelo. A verificação do sistema de arquivos mostra apenas se o Windows marcou a unidade para `chkdsk`.
- **Pendrive bootável:** grava somente ISOs do Linux. Pendrive de instalação do Windows só pode ser feito no Windows 10/11.
- **Backup na nuvem:** usa o rclone 1.63.1, a última versão que roda no Windows 7. Sites que exigem criptografia mais nova podem recusar a conexão do Windows 7.


- Ao abrir, o Windows pede **permissão de administrador**. Ela é necessária para ler os contadores dos discos e os sensores de temperatura.
- Se o teste de desempenho não mostrar a temperatura, clique em **"Instalar leitor de temperatura"** (Windows 10 versão 1809 ou mais novo, 64 bits). O programa baixa o LibreHardwareMonitor, instala o driver assinado PawnIO e só diz "Instalado" depois de ler o processador. Os dois são gratuitos e precisam de internet uma única vez. O driver fica no computador; para tirar, desinstale o PawnIO nos aplicativos do Windows.
- A análise de saúde do disco pode levar alguns minutos, porque verifica o sistema de arquivos de cada unidade.

## Estrutura

| Pasta / arquivo | Conteúdo |
|---|---|
| `src/main.rs` | Janela principal, ficha técnica e PDF |
| `src/saude.rs`, `src/saude.ps1` | Saúde do disco |
| `src/backup.rs` | Backup antes de formatar (local e nuvem) |
| `src/teste.rs`, `src/temperatura.ps1` | Teste de desempenho e leitura de temperatura |
| `src/sensor.rs` | Instalação do leitor de temperatura |
| `src/coletar.ps1` | Coleta das informações no Windows |
| `preparar-compilador.ps1` | Instala o que faltar para compilar (usado pelos `COMPILAR-*.bat`) |
| `src/otimizar.rs` | Otimização do Windows |
| `src/usb.rs`, `src/usb_*.ps1` | Download de ISO e pendrive bootável |
| `src/tema.rs` | Design system (cores, fontes, componentes) |
| `src/pdf.rs` | Geração do PDF |
| `src/etiqueta.rs` | Etiqueta com QR code |
| `assets/` | Logo, ícones e fontes |

Tecnologias: Rust, egui/eframe e PowerShell/WMI.

## Créditos

- Ícones: [coolicons](https://github.com/krystonschwarze/coolicons), de Kryston Schwarze, licença MIT (`assets/icons/LICENSE-coolicons.txt`).
- Fonte: Space Grotesk, licença SIL OFL (`assets/fonts/LICENSE-SpaceGrotesk-OFL.txt`).

---

<p align="center">JL2 Solutions · 2026</p>

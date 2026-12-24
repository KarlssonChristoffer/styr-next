# Beroenden i Styr på Windows
<!-- för: Christoffer -->
<!-- covers: Cargo.toml, Cargo.lock, server/Cargo.toml, shell/Cargo.toml, server/src/, server/tests/, shell/src/, shell/build.rs, app/package.json, app/package-lock.json, app/src/, app/vite.config.ts, app/tsconfig.json, build.sh -->

## Utfall på Windows x64 den 24 december 2026

**Servern och testerna använder nu samma WebSocket-version, 0.29.0.** [Ändringen i #17](https://github.com/KarlssonChristoffer/styr-next/pull/17) ingår i [99773d97](https://github.com/KarlssonChristoffer/styr-next/tree/99773d9786193af589dcc66e908139d9b49f9ad9). Jämfört med 09c2ad22 minskade antalet Rust-paketversioner som bara behövs för tester från 8 till 5. Tre försvann ur både Windows-trädet och låsfilen – `tokio-tungstenite` 0.27.0, `tungstenite` 0.27.0 och `utf-8` 0.7.6.

Med [samma räknemetod](#så-kontrolleras-siffrorna) är de 203 ordinarie paketversionerna och de 90 som tillkommer vid bygge oförändrade. Med tester sjönk summan från 301 till **298**. Hela Cargo.lock gick från 497 till 494 externa poster. npm ligger kvar på 71 paketversioner för Windows x64.

Installationsprogrammet levererar Styrs fönster och server. Användaren installerar varken byggverktygen eller testpaketen separat. Räkningen säger inget om installationsfilens storlek.

## Uppdatering av win32job till 2.1.0

`win32job` 2.0.3 var ensam om att dra in den äldre familjen `windows` 0.61. Version 2.1.0 använder 0.62, som Tauri redan har med sig. Bara Cargo.lock ändras. Jämfört med 20beb636 försvinner nio poster – `windows` 0.61.3, `windows-collections` 0.2.0, `windows-core` 0.61.2, `windows-future` 0.2.1, `windows-link` 0.1.3, `windows-numerics` 0.2.0, `windows-result` 0.3.4, `windows-strings` 0.4.2 och `windows-threading` 0.1.0.

| Externa Rust-paket, Windows x64 | Före | Efter |
|---|---:|---:|
| Ordinarie | 203 | 194 |
| Tillkommer vid bygge | 90 | 90 |
| Tillkommer för tester | 5 | 5 |
| **Sammanlagt** | **298** | **289** |
| Externa poster i Cargo.lock | 494 | 485 |

Räkningen gjordes på Linux, där byggdelen visar 87. `vswhom`, `vswhom-sys` och `winreg` tillkommer när bygget körs på Windows och är medräknade här. De ändrade raderna i `win32job` lägger till en ny fråga om resursanvändning. Anropen i `server/src/main.rs` är oförändrade. Servern har typkontrollerats för Windows men inte körts där. Kontrollera på Windows att underprocesserna avslutas när `styrd` avbryts.

## Historisk jämförelse före #17

Jämförelsen gäller [gamla Styr · 40c2655c](https://github.com/KarlssonChristoffer/styr/tree/40c2655cfdcb3600820be0a0338dea62e7315362) och [styr-next · 09c2ad22](https://github.com/KarlssonChristoffer/styr-next/tree/09c2ad22c706939c0001123ae805112ece4fd8e1) på Windows x64 med MSVC. Gamla Styr hade fler uppgifter. En del av minskningen kommer av att dessa funktioner har lämnats utanför [nya Styrs mål](PROJECT.md).

### Hur många paket behövde vi följa?

Direkta paket är de projektet själv väljer. Indirekta paket kommer med dem. Tabellen räknar varje externt namn och version en gång inom respektive ekosystem. En version som både programmet och testerna använder räknas till programmet.

| Rust, hela Windows-arbetsytan | Gamla | Nya |
|---|---:|---:|
| Direkta ordinarie beroenden | 36 | 15 |
| Indirekta ordinarie beroenden | 268 | 188 |
| **Ordinarie tillsammans** | **304** | **203** |
| Tillkommer vid bygge, inklusive procedurmakron | 91 | 90 |
| Tillkommer för tester och provprogram | 1 | 8 |
| **Sammanlagt på Windows** | **396** | **301** |
| Ytterligare externa poster i Cargo.lock | 213 | 196 |

Servern ensam går från 239 till 96 ordinarie paketversioner (`hubd` och `styrd`). Skalet har 141 i båda fallen (`hub-app` och `styr`). Med byggverktyg är motsvarande antal 285 → 114 och 233 → 233. Server och skal delar paket. Antalen beskriver beroendeträdet, inte antal installerade program, kod som länkaren behåller, filstorlek eller starttid.

| npm, Windows x64 enligt låsfilen | Gamla | Nya |
|---|---:|---:|
| Direkta under dependencies | 20 | 8 |
| Indirekta under dependencies | 110 | 1 |
| Direkta utvecklingsverktyg | 9 | 8 |
| Indirekta utvecklingsberoenden | 66 | 54 |
| **Unika namn och versioner** | **205** | **71** |
| Extra installationsplats för samma version | 1 | 1 |
| Platser för andra plattformar | 35 | 36 |
| **Alla platser i package-lock.json utom roten** | **241** | **108** |

npm beskriver hur appen byggs. Svelte är exempelvis deklarerat som utvecklingsverktyg men används i fönstret. Den enda indirekta posten under dependencies i nya appen är typdefinitioner, `@types/trusted-types` via DOMPurify. De två platserna för `magic-string` 1.5.3 räknas som en version. Gamla appen hade motsvarande dubblering för `obug` 3.0.0.

### Vad försvann och vad användes fortfarande?

- **Server.** Direktkontakt med Claude Code ersätter behovet av agent-client-protocol. Bland de gamla direkta valen finns även terminalhantering, nyckelring, kalkylblad, QR-koder, systemstatistik och loggverktyg. Nya servern använder anyhow för fel, axum och tower-http för API och åtkomst från fönstret, tokio och futures för asynkront arbete, rusqlite med inbyggd SQLite för historik, serde och serde_json för data, base64 för bilder samt uuid för identifierare och slumpvärden. Både v4 och v7 används.
- **Skal.** Tauri, dialog och aviseringar används i `shell/src/main.rs`. serde_json används av både skal och server. Därför ger elva direkta val i servern och fem i skalet femton unika. tauri-build är det direkta byggberoendet i båda generationerna. Det registrerar bland annat tillåtna kommandon i `shell/build.rs`.
- **Windows.** win32job kopplar underprocesserna till serverns livstid. Rusts kontroll av enbart biblioteket pekade ut paketet som oanvänt. Det används i körbara `server/src/main.rs:36–44`. windows-sys används för fönster och länkar i `shell/src/main.rs`. Båda ingår i de femton. Gamla Styr hade även keyring direkt för Windows och libc direkt för Linux med GNU. Posterna utanför Windows-trädet i Cargo.lock ska inte raderas manuellt.
- **Fönster.** Sju extra typsnitt, två terminalpaket, html-to-image, KaTeX och Mermaid har försvunnit. Båda Geist-typsnitten importeras i `app/src/main.ts`. Tauri-API, dialog och aviseringar används i `app/src/lib/native.ts`. I `app/src/lib/markdown.ts` tolkar marked texten, DOMPurify rensar HTML och highlight.js färglägger kod. Att stryka det sista tar bort färgläggningen. Behåll rensningen av agentens innehåll.
- **Appbygge och prov.** Vite, Svelte, dess Vite-plugin och Tauri CLI bygger appen. TypeScript, @tsconfig/svelte och svelte-check används för typkontroll. Vitest kör testerna och levererar även `vitest/config` till Vite. Gamla täckningsverktyget @vitest/coverage-v8 är borta. Windows-varianterna av Tauri CLI, Rolldown och Lightning CSS samt Vites valfria napi-windows-process-start-time ingår i de nya utvecklingsposterna.
- **Servertester.** reqwest används som HTTP-klient, tempfile isolerar provdata och tokio-tungstenite ansluter en provklient. I gamla Styr var både reqwest och tokio-tungstenite direkta ordinarie beroenden. Att testkolumnen växer beror delvis på den flytten. Övriga fem tillkommande versioner i nya testträdet är ipnet, try-lock, want, tungstenite 0.27 och utf-8.
- **Utanför pakethanterarna.** Windows-fönstret behöver WebView2. Claude Code kör själva arbetet. Git och gh används för projekt- och PR-information, OpenSSH för fjärrtrådar. Playwright används separat i webbläsarprovet. De ingår inte som egna poster i tabellernas summering av projektpaket.

## Historiska rekommendationer för 09c2ad22

### 1. Ta bort det äldre WebSocket-spåret i testerna (genomfört i #17)

Axum drar redan in tokio-tungstenite 0.29.0 med anslutning och handskakning. `server/Cargo.toml` väljer 0.27 till testerna. I Windows-trädet kommer utf-8 0.7.6 enbart via tungstenite 0.27.0 och tokio-tungstenite 0.27.0. Behåll testets direkta deklaration men rikta den mot 0.29. Ingen ändring av serverns kommunikation behövs för det.

**Provat före ändring.** Jag byggde `server/tests/threads.rs` med Cargo och länkade sedan samma oförändrade testkälla med rustc mot vardera versionen genom `--extern tokio_tungstenite`. Båda testprogrammen listade 28 tester. Ett separat prov med `tokio::io::duplex`, WebSocket-handskakning och text i båda riktningarna gick igenom med båda versionerna. Ingen port öppnades.

**Godkänn först när** ett nytt låst bygge utan 0.27 klarar hela trådsviten med provagent på Windows, Linux och macOS, särskilt återanslutning och nekad åtkomst. Kontrollera att de tre gamla posterna försvunnit och att ordinarie Windows-trädet är oförändrat. De 28 testerna byggdes och listades här, de kördes inte.

### 2. Minska serverns användning av futures

Den enda direkta användningen i produktkoden är returtypen `BoxFuture` i `server/src/claude.rs:81`. Den kan uttryckas med standardbibliotekets Pin, Box, Future och Send. Flytta då futures till testberoenden för StreamExt och SinkExt i `server/tests/threads.rs`. I dag är futures den enda vägen till futures-executor i det ordinarie Windows-trädet. Mindre futures-delpaket behövs fortfarande av Axum. Detta minskar produktens direkta beroenden men behöver inte minska låsfilen.

**Godkänn först när** den ordinarie servergrafen saknar futures och futures-executor, motorn fortfarande kan strömma text och stoppas, och trådtesterna går igenom. Typbytet har inte genomförts här.

### 3. Begränsa funktioner bara där det ger något

Tokio väljer `full`. Servern använder nät, processer, signaler, tid, synkronisering, asynkron läsning och skrivning, makron och flertrådad körning. Jag hittade inga direkta anrop till Tokios filsystem eller standardströmmar. Prova ett smalare urval separat. Kontrollera med `cargo tree -e features -i tokio -p styrd` vilka funktioner andra paket ändå aktiverar. Behåll ändringen bara om låsta byggen och alla tester fungerar och jämförelsen visar en faktisk vinst. Ingen uppmätt hastighetsvinst finns i denna granskning.

## Så kontrolleras siffrorna

Kör från respektive versions rot. För gamla Styr lägg till `--exclude mock-agent` för de två första raderna. Det lokala provprogrammet hör till tredje raden. För direkta paket lägg till `--depth 1` på första raden. För enskilda program ersätt `--workspace` med `-p styrd` eller motsvarande namn.

```text
cargo tree --locked --target x86_64-pc-windows-msvc --workspace --prefix none -e normal,no-proc-macro
cargo tree --locked --target x86_64-pc-windows-msvc --workspace --prefix none -e normal,build
cargo tree --locked --target x86_64-pc-windows-msvc --workspace --prefix none -e normal,build,dev
```

Räkna unika par av de första två orden per paketlinje efter att arbetsytans egna paket tagits bort. Skillnaden mellan mängderna ger tillkommande bygg- respektive testpaket. Jämför sista mängden med externa poster i Cargo.lock. För npm, läs `packages` i `app/package-lock.json`, hoppa över roten, välj poster som tillåter win32 och x64 enligt os och cpu, dela efter dev och räkna unika paketnamn efter sista node_modules/ tillsammans med version. Valfria kompatibla poster ingår. Det är en inventering av låst urval, ingen mätning av installerad storlek.

Vid den ursprungliga jämförelsen på 09c2ad22 gick paketkontrollen, appens typkontroll, 46 apptester, produktionsbygget av appen, 16 Rust-bibliotekstester, två SSH-tester med provdata, återställningsprovet och Clippy igenom på Windows. Ett valfritt prestandaprov var avstängt. Inget installationspaket byggdes. Gamla Styr lästes enbart för jämförelsen.

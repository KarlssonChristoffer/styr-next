# Styr

Ett fönster på min Windows-dator där jag startar en kodagent, ser vems tur det är och kan fortsätta i samma tråd. Första målet är en hel arbetsdag utan att behöva öppna en terminal för att förstå vad agenten gör.

**Provversion 0.3.0.** [Min första arbetsdag](docs/PROJECT.md) · [Drift och säkerhet](docs/DRIFT.md) · [SSH](docs/STYR-SSH.md) · [För agenter](AGENTS.md)

## Prova på Windows

1. Öppna den gröna körningen för rätt commit under Actions → styr. Hämta och packa upp `styr-windows`. Den finns i sju dagar. Paketet är osignerat.
2. Avsluta pågående arbete före installationen. Den här versionen har samma appidentitet och datamapp som den tidigare **nya** Styr. [Säkerhetskopiera först](docs/DRIFT.md#återställning).
3. Välj en lokal provmapp och be agenten läsa README, föreslå en förbättring och vänta. Stäng fönstret, öppna igen och svara. Kontrollera att du ser en enda tråd med både förslaget och ditt svar.

## Första leveransen

Den privata historiken börjar med en plan. Koden utgår från `ny-styr` vid `57b54c8`, SSH-servern `b83224c`, SSH-fönstret `0cd3c19` och uppföljningarna till och med `97a2145` i KarlssonChristoffer/styr. Gamla Hub ingår inte. Senare ändringar i det gamla repot förs inte över automatiskt.

## Utveckling

Node 24, npm, Rust med 2024 edition och Git Bash på Windows. Windows-bygget behöver MSVC, Windows SDK och WebView2. Kör från projektroten.

```sh
npm ci --prefix app
node --test tests/package.test.mjs
npm run check --prefix app
npm test --prefix app
cargo fmt --check -p styrd
cargo clippy --locked -p styrd --all-targets -- -D warnings
cargo test --locked -p styrd
bash build.sh
```

Bygget lägger installationsfilen under `target/release/bundle/nsis/` i Cargos målmapp. [Testerna och gränserna mellan delarna](docs/ARCHITECTURE.md).

<!-- för: Christoffer -->
# En tråd på en annan dator
<!-- covers: server/src/ssh.rs, server/src/claude.rs, server/src/threads.rs, server/src/api.rs, server/tests/ssh.rs, server/tests/ssh_live.rs -->

Ange till exempel `ssh://bygg/home/dev/projekt` som mapp när du startar en tråd. `bygg` är ett namn som
din vanliga SSH-klient känner till. Användarnamn, port och nyckel hör hemma i SSH-inställningarna.
Skriv hela sökvägen, även om den innehåller mellanslag. Du kan välja mappen igen bland de senast använda.

- Välj bara en dator du litar på. Den tar emot det du skickar i chatten, även bilder.
- SSH måste redan känna igen datorns värdnyckel och kunna logga in utan frågor. Styr vidarebefordrar
  varken SSH-agenten eller portar. Första gången får du kontrollera värdnyckeln separat.
- Fjärrdatorn behöver ett skal som förstår vanliga Unix-kommandon och en inloggad Claude Code som kan
  startas med `claude` via SSH. Styr letar först i `~/.local/bin` och sedan i befintlig `PATH`.
  Använd inte detta på en dator som kräver ett annat startkommando.
- Filer, Git-gren och Claudes eget samtal finns på fjärrdatorn. Styr sparar trådens historik lokalt.
  Behåll samma SSH-namn för samma dator. Efter omstart använder nästa meddelande samma samtals-id.
  Om anslutningen bryts, kontrollera vad som hann köras innan du ber agenten försöka igen.
  Ett tvångsstopp stänger SSH och kan lämna startade program kvar på fjärrdatorn.

## Prova

Välj en tom testmapp på fjärrdatorn. Be agenten visa arbetsmappen och komma ihåg ett ord.
Starta om Styr, öppna tråden och fråga efter ordet. Prova sedan en ny tråd med en mapp som saknas.
Du ska se ett fel om fjärrmappen och inget arbete ska starta lokalt.

## Fjärrkörning i den här miljön

När STYR_CLAUDE är satt är all SSH-körning i Styr spärrad. Det håller provagenten lokal även vid filförslag.
Att skriva i rutan startar ingen fjärragent. Filförslag med @ kan däremot läsa filnamn via SSH i vanlig drift.

Använd en arbetsmiljö med ett fungerande startkommando. På själva tincan krävs ett separat startskript.
Välj därför inte värden tincan direkt i Styr. Använd aldrig administratörskontot. Administratörsjobb
lämnas till Countersign och du granskar dem separat i review.

Ett ja till SSH gäller den exakta adressen. Ett ja till en lokal mapp, en annan dator eller en överordnad fjärrmapp räcker inte. Ändra inte vad ett redan godkänt SSH-namn pekar på. För en äldre tråd utan godkännande, välj samma adress i Ny tråd, godkänn där och gå tillbaka till den befintliga tråden. Egen kopia erbjuds bara lokalt.

## Kontrollera startvägen i workshop

Styr använder samma konto och sökväg för varje nytt samtal och när ett gammalt samtal fortsätter.
Prova först från en terminal med Bash. Det här läser bara versionsnummer, kontostatus och devkits länkar.

```sh
ssh -T -S none -oBatchMode=yes -oStrictHostKeyChecking=yes -oClearAllForwardings=yes -oForwardAgent=no -oForwardX11=no workshop '
  export PATH="$HOME/.local/bin:$PATH"
  command -v check && "$HOME/devkit/install.sh" check &&
  command -v claude && claude --version && claude auth status >/dev/null
'
```

Om kontrollen stannar efter devkit behöver SSH-användaren ett eget körbart `claude`.
Claude-appens privata filer kan bytas ut när appen uppdateras. Länka inte till dem.
Homelabs uppdatering på värddatorn gäller inte automatiskt i workshop.

**För granskning före installation** — använd [Claude Codes ordinarie Linux-installation](https://code.claude.com/docs/en/setup)
som vanlig användare i workshop. Följande förslag hämtar installationsskriptet till en tillfällig fil,
visar det och kräver ett uttryckligt ja innan det körs. Det ändrar användarens installation.
Kontrollera sedan startvägen ovan. Om kontot behöver logga in görs det i workshop med `claude auth login`.
Kopiera inga nycklar från värddatorn.

```bash
(
  set -eu
  installer=$(mktemp)
  trap 'rm -f -- "$installer"' EXIT
  curl -fsSL https://claude.ai/install.sh -o "$installer"
  less "$installer"
  read -r -p 'Installera Claude Code för denna användare? Skriv ja: ' answer
  [ "$answer" = ja ] && bash "$installer"
)
```

## Prova utan att röra ett pågående jobb

Skapa en tom Git-mapp i workshop. Använd bara den utskrivna sökvägen i provet.

```sh
d=$(mktemp -d) && cd "$d" && git init -q -b main &&
  git -c user.name=Trial -c user.email=trial@example.invalid commit -q --allow-empty -m Start &&
  git switch -q -c ssh-probe && pwd
```

- När programmet saknas kan du sätta `STYR_TEST_SSH` till provmappens fullständiga SSH-adress och köra
  `cargo test --locked -p styrd --test ssh_live -- --ignored`. Testet godkänner adressen i en tillfällig
  databas och skickar en fråga. Om Claude finns kan det kosta pengar. Efter omstart och samma meddelande-id
  ska det finnas ett enda misslyckat försök och ett oskickat meddelande.
- När startvägen fungerar, be agenten visa `pwd`, `git branch --show-current`, vilken regel från devkit
  som gäller före nya beroenden och resultatet av `check`. Mappen ska vara provmappen och grenen `ssh-probe`.
  Prova minnesordet ovan. Be sedan agenten vänta, välj Stopp och fortsätt i samma tråd.
- Om en anslutning bryts kan arbetet ha hunnit börja. Kontrollera provmappen och eventuella kvarvarande
  processer innan du skickar något igen. Ett nytt meddelande får ett nytt id. Styr kan inte garantera att
  ett externt kommando bara körs en gång. Styr byter aldrig till en lokal agent när SSH misslyckas.

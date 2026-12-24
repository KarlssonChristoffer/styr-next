<!-- för: Christoffer -->
# En tråd på en annan dator
<!-- covers: server/src/ssh.rs, server/src/claude.rs, server/src/threads.rs, server/src/api.rs, server/tests/ssh.rs -->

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

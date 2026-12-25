# Så samordnar vi Styr
<!-- för: Christoffer -->

Du följer och styr arbetet i ett Claude-projekt, även från mobilen. Projektets samordnare tar emot det du skriver och startar en tråd
per uppgift. Resultat och frågor kommer i tråden. Det här beskriver hur vi utvecklar Styr, inte vad Styr gör.

Tills vidare byggs Styr bara med Claude. Det begränsar inte vilka agenter Styr ska fungera med, se [projektmålen](PROJECT.md#any-agent-any-harness).

Claude-projektets instruktioner och dina senaste besked går före det här dokumentet. Säger de emot varandra ska dokumentet rättas.

## När jag tittar in

Rapporten börjar med vad du kan prova och vad som behöver ditt beslut. Sedan kommer vad som har ändrats, vad som är bevisat och
på vilken commit, vad som inte är provat och vem som tar nästa steg. Varje beslut får en rekommendation med skäl.
Tystnad är aldrig ett ja. Ett uteblivet svar lämnar beslutet öppet.

## Så väljer vi arbete

1. Läs senaste beskedet från dig, [projektmålen](PROJECT.md) och de öppna grenarna. Håll isär gamla Styr och styr-next.
   Homelab och devkit anger hur vi arbetar. De och Countersign ändras inte som en del av Styr.
2. Börja bara på det du har sagt ja till. Det behöver inte alltid vara något igång. När det du godkänt är klart redovisar
   samordnaren läget och väntar på dig.
3. Fungerande backend, data och säkerhet går före utseende och nya funktioner. Kontrollera att en äldre rapport fortfarande gäller
   i den senaste samlade versionen.
4. En tråd har en uppgift och en gren. Uppdraget anger startcommit, vad som ska bevisas och vad som inte får röras.
   Sonnet tar tydliga uppgifter, Opus tar analys och granskning. En tråd ansvarar för att föra ihop ändringar i samma filer.
5. Vid avbrott, kontrollera först om jobbet lever och om något redan har sparats. Skicka aldrig om ett osäkert jobb på chans.

Det finns ingen schemalagd kontroll, så uppföljningen kan dröja. Den som lovar att följa upp något senare ska först ha provat att väckningen fungerar.
En startad tråd är inte ett levererat resultat.

## Var vi kör

- Claude i molnet passar för isolerade uppgifter i styr-next. Det som inte är pushat kan försvinna.
- Windows och den installerade appen provas på en PC. Följ [driftreglerna](DRIFT.md). Ett prov i Chrome på Linux visar inte att
  Windowsappen fungerar.
- Arbete på en annan dator går över vanlig SSH enligt [startkontrollen](STYR-SSH.md). Använd aldrig en administratörsprofil.

## När något är klart

Följ [projektreglerna](../AGENTS.md) och [testbeskrivningen](ARCHITECTURE.md). Klart betyder kört på riktigt, med ett test som
var rött före rättningen. Arbeta i isolerade testmiljöer och pusha fungerande steg på grenen. Kontrollera slutkoder, devkit-regler
och dokumentation. Skilj mellan vad agenten rapporterat, vad som verifierats på samma commit och vad som återstår.
En simulering visar bara det som simulerades. Ange hur du själv kan upprepa provet.

Någon annan än författaren granskar den exakta commiten. Ändras den behövs en ny granskning. Nya tester som visar ett
säkerhetsfel hålls utanför det publika repot tills rättningen är pushad, oavsett vem som skriver dem.

- **Integrationsgrenen** får flyttas fram utan att fråga dig, när commiten är granskad och de fyra obligatoriska jobben är gröna:
  fönster, server på Linux, server på Windows och installer. macOS-jobbet körs bara när någon startar det för hand.
  Bara framåt, aldrig med force-push.
- **`main`** kräver dessutom ditt ja för just den commiten och att någon annan än författaren slår ihop ändringen.
  Ändras commiten behövs ett nytt ja.

Radera inga grenar utan ditt ja.

## Vad du alltid får frågan om

- Produktval, nya beroenden och kostnader.
- Inloggning, bredare åtkomst och ingrepp på värddatorn.
- Sammanslagning till `main`, publicering, installation och byte av förhandsvisningen.

Frågan säger vad det gäller, vem som påverkas och vad vi rekommenderar. Arbete du redan godkänt och som inte beror på svaret går vidare.

Samordnaren avgör själv hur isolerade tester och återställbara ändringar görs inne i arbetsmiljön, även lokala testportar.
Förhandsvisningen ligger bakom inloggning och har bara exempeldata. Flytta aldrig en riktig agentserver eller privata trådar dit.
Administratörsjobb går via Countersign enligt [driftreglerna](DRIFT.md). Skriv aldrig ut nycklar eller hela agentloggar.
Lägg inget privat i det här repot. Det är publikt.

Skriv **pausa** till samordnaren för att stoppa nya uppdrag. Pågående jobb lämnas i fred.
Använd befintlig kvot. Starta inte betald extraanvändning. Vid kvotstopp väntar vi på återställning.

## Om en ny samordnare tar över

Det får bara finnas en samordnare. Bekräfta att den förra har slutat och att du har godkänt bytet. Läs bara tills dess.
Varje överlämning anger ansvarig tråd, gren, exakt commit, provresultat och nästa steg. Den ligger utanför det här repot.
En gammal rapport är en ledtråd. Bekräfta läget mot GitHub innan något markeras som klart eller startas om.

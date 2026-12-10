// Reports who this page is and whether it can read the file of another extension named by `?target=`.
const target = new URL(location.href).searchParams.get("target");
let reach = "skipped";
if (target) {
    try {
        reach = (await fetch(target)).status;
    } catch (error) {
        reach = "blocked:" + error.name;
    }
}
document.title = "OTHER:" + JSON.stringify({ origin: location.origin, reach });

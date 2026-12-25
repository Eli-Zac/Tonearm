// Dresses the site for a holiday, by the visitor's own clock. All a page
// carries of it is this check: the theme itself, in its own folder, is only
// downloaded while it is on. `?christmas=1` or `?christmas=0` asks for it on
// or off on any date.
const asked = new URLSearchParams(location.search).get("christmas");
if (asked ? asked === "1" : new Date().getMonth() === 11) import("/christmas/theme.js");

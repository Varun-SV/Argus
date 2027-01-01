/* Feeds the shared Fleet view from the read-only page `argus-next fleet start` opens. */
"use strict";

(() => {
  async function read(path) {
    const response = await fetch(path, { cache: "no-store" });
    if (response.status === 404) return null;
    if (!response.ok) throw new Error("HTTP " + response.status);
    return response;
  }
  const json = async (path) => { const response = await read(path); return response && response.json(); };
  const address = (id) => "/api/runs/" + encodeURIComponent(id);
  FleetView.mount(document.getElementById("fleet"), {
    overview: () => json("/api/fleet"),
    run: (id) => json(address(id)),
    events: (id, after) => json(address(id) + "/events?after=" + after),
    async picture(id, stamp) {
      const response = await read(address(id) + "/picture?stamp=" + stamp);
      return response && URL.createObjectURL(await response.blob());
    },
  });
})();

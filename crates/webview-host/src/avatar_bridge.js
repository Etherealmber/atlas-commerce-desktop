// Feeds the native profile badge from the same non-secret avatar pixels shown
// in the web profile button. It never reads credentials or session storage.
(() => {
  const endpoint = "/__atlas/shell-avatar";
  let lastSignature = "";
  let busy = false;

  const clearAvatar = () => {
    if (!lastSignature) return;
    lastSignature = "";
    fetch(endpoint, { method: "DELETE", cache: "no-store" }).catch(() => {});
  };

  const sendBlob = (blob, signature) => {
    if (!blob || !blob.type.startsWith("image/") || blob.size > 512 * 1024) return;
    lastSignature = signature;
    fetch(endpoint, {
      method: "POST",
      cache: "no-store",
      headers: { "Content-Type": blob.type },
      body: blob,
    }).then((response) => {
      if (!response.ok) throw new Error("avatar upload failed");
    }).catch(() => {
      if (lastSignature === signature) lastSignature = "";
    });
  };

  const canvasBlob = (canvas) => new Promise((resolve) => canvas.toBlob(resolve, "image/png"));

  const sync = async () => {
    if (busy) return;
    if (document.visibilityState === "hidden") return;
    const button = document.querySelector(".ac-topbar-user-btn");
    if (!button) {
      clearAvatar();
      return;
    }

    const image = button.querySelector("img.ac-topbar-avatar");
    if (image) {
      const source = image.currentSrc || image.src || "";
      const signature = "img:" + source;
      if (!source || signature === lastSignature) return;
      if (!image.complete || !image.naturalWidth) return;
      busy = true;
      try {
        const canvas = document.createElement("canvas");
        canvas.width = 128;
        canvas.height = 128;
        const context = canvas.getContext("2d");
        if (!context) return;
        context.drawImage(image, 0, 0, 128, 128);
        sendBlob(await canvasBlob(canvas), signature);
      } catch {
        /* keep the native initials fallback */
      } finally {
        busy = false;
      }
      return;
    }

    const svg = button.querySelector("svg.ac-topbar-avatar");
    if (!svg) {
      clearAvatar();
      return;
    }
    const clone = svg.cloneNode(true);
    clone.setAttribute("width", "128");
    clone.setAttribute("height", "128");
    const markup = new XMLSerializer().serializeToString(clone);
    const signature = "svg:" + markup;
    if (signature === lastSignature) return;
    busy = true;
    const url = URL.createObjectURL(new Blob([markup], { type: "image/svg+xml" }));
    try {
      const raster = new Image();
      raster.src = url;
      await raster.decode();
      const canvas = document.createElement("canvas");
      canvas.width = 128;
      canvas.height = 128;
      const context = canvas.getContext("2d");
      if (!context) return;
      context.drawImage(raster, 0, 0, 128, 128);
      sendBlob(await canvasBlob(canvas), signature);
    } catch {
      /* keep the native initials fallback */
    } finally {
      URL.revokeObjectURL(url);
      busy = false;
    }
  };

  sync();
  const avatarTimer = window.setInterval(sync, 1500);
  window.addEventListener("pagehide", () => window.clearInterval(avatarTimer), { once: true });
  window.addEventListener("atlas-profile-changed", sync);
  window.addEventListener("atlas-avatar-changed", sync);
  document.addEventListener("visibilitychange", () => {
    if (document.visibilityState === "visible") sync();
  });
})();

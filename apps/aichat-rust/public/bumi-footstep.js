(() => {
  // The original single impact, bundled here for decoding inside the scripts-only iframe.
  const sample = [
    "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",
    "ymc9+DJ8z0LM9tTShxXJY1JSzIifL99dfvHmKeJ/uXPQifcKe6ydJlJI6qGJGbmeRZeskiRg64WEd/Q0YklJiv3bUGFLZIK/",
    "UMOiqkYGlJxRJhRrmqp4NQqyDwdRJSaVh4ONRDIiyPCZ+kf8t4ZKXTdx4svaxb+jEJJqfQ6zeFagq6NKTauTG055jKfxpCfZ",
    "jXZWsOp1P+0jyszYsfLhVmf+vqXm5Ehw+MZEX0F82pQuFdDh8Pno2x9weS2zqnSzIyz/GP/7csQyAw6yCwQNhG/B1q7gRZYN",
    "AfUuEbmnFL8/LItb7AjvWIiFQtZIaNBYJDFoTLuTQjQOI8IXlIIOT1iKk+/UCRmOHl5qnoAUh4lrZ5U9/TMvNAZyNSzlXFCf",
    "R3Qygfe/63PI0M43v00O1UpGa1NqWra81cuzh7N/Yx+yw2OfSl9gz/RmDFwVEbC+f7Y786W+KLdpvuxv5v1L8yoAVKUdDehJ",
    "cvzjZmExlFk+qwCOAQUFEpI5VVrm1slEiRKqNI43mcqZKJJPLEjRKqsNQE1UmPOKWFEqXw/9YdhhVpdDNiIm0CuDSgaItevB",
    "WIg6IuFQ0gsHYMrdXwaPQVDT4VcWWdEpVxYe69bioTlqzo0YBQDVTEFNRTMuMTAwVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVV",
    "VVVVVVVV//twxE6DzqTK8CwYa8AAADSAAAAEVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVV",
    "VVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVV",
    "VVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVV",
    "VVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVV",
    "VVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVQ==",
  ].join("");

  window.createBumiFootstepAudio = () => {
    const Audio = window.AudioContext || window.webkitAudioContext;
    if (!Audio) return;
    let context;
    try {
      context = new Audio({ latencyHint: "interactive" });
    } catch {
      return;
    }
    let buffer;
    let activeSource;
    const bytes = Uint8Array.from(atob(sample), byte => byte.charCodeAt(0));
    const ready = context.decodeAudioData(bytes.buffer).then(decoded => { buffer = decoded; }, () => {});

    function stop() {
      if (!activeSource) return;
      activeSource.stop();
      activeSource = undefined;
    }

    return {
      ready,
      async resume() {
        if (context.state !== "running" && context.state !== "closed") {
          await context.resume().catch(() => {});
        }
      },
      play() {
        if (!buffer || context.state !== "running") return false;
        stop();
        const source = context.createBufferSource();
        source.buffer = buffer;
        source.connect(context.destination);
        source.onended = () => {
          source.disconnect();
          if (activeSource === source) activeSource = undefined;
        };
        source.start();
        activeSource = source;
        return true;
      },
      stop,
      dispose() {
        stop();
        void context.close().catch(() => {});
      },
    };
  };
})();

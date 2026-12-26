// Implements 13:7:10, 13:7:10b, 13:15:2b, 13:15:3e, 13:15:2d, 13:15:3, 13:15:3a, 13:15:3b, 13:15:3c, 13:15:3d, 13:15:4c, 13:15:6a, 13:15:6c, 13:15:6i —
// the watch page's player. It appends the stream's fMP4 fragments itself through Media Source (ManagedMediaSource on
// iPhones), or hands the playlist to the browser's own HLS player without it; holds the last frame and lays the
// waiting panel over it when it reaches the end of what is drawn; plays the date's song through Web Audio, looping
// (under a captioned stream throughout, and under a voiced one, whose fragments carry their own sound, only while it
// holds the last frame); and carries the public switch. The markup is dma-site's `watch.rs`, which runs this inline.
(function () {
  "use strict";
  var WAIT_PANEL_MS = 1500; // 13:15:3a: a short gap shows nothing
  var NEAR_END = 1.0; // seconds from the end of what is appended that counts as reaching it (players stop short of it)
  var LIVE_BEHIND = 4; // Live keeps this far behind the newest fragment (13:15:3d)
  var POLL_MS = 2000;
  var SONG_GAIN = 0.6;

  function q(root, sel) { return root.querySelector(sel); }

  function has(b, i, s) {
    for (var k = 0; k < 4; k++) if (b[i + k] !== s.charCodeAt(k)) return false;
    return true;
  }
  // 13:15:6i: a voiced stream's init has a sound track (mp4a) beside the video
  function soundIn(init) {
    var b = new Uint8Array(init);
    for (var i = 4; i + 4 < b.length; i++) if (has(b, i, "mp4a")) return true;
    return false;
  }
  function codecOf(init) {
    var b = new Uint8Array(init);
    var sound = soundIn(init) ? ', mp4a.40.2"' : '"';
    for (var i = 4; i + 8 < b.length; i++) {
      if (has(b, i, "avcC")) {
        var h = function (x) { return ("0" + x.toString(16)).slice(-2); };
        return 'video/mp4; codecs="avc1.' + h(b[i + 5]) + h(b[i + 6]) + h(b[i + 7]) + sound;
      }
      if (has(b, i, "hvcC")) return 'video/mp4; codecs="hvc1.1.6.L93.B0' + sound;
    }
    return 'video/mp4; codecs="avc1.640028' + sound;
  }

  function parsePlaylist(text) {
    // segs: every fragment with where it starts and ends in the date, from #EXTINF (13:15:3e)
    var out = { map: null, segs: [], ended: false };
    var at = 0, len = 0;
    text.split("\n").forEach(function (l) {
      l = l.trim();
      if (!l) return;
      if (l.indexOf("#EXT-X-MAP:") === 0) {
        var m = /URI="([^"]+)"/.exec(l);
        if (m) out.map = m[1];
      } else if (l === "#EXT-X-ENDLIST") {
        out.ended = true;
      } else if (l.indexOf("#EXTINF:") === 0) {
        len = parseFloat(l.slice(8)) || 0;
      } else if (l[0] !== "#") {
        out.segs.push({ name: l, start: at, end: at + len });
        at += len;
        len = 0;
      }
    });
    return out;
  }

  function start() {
    var root = document.getElementById("sd-watch");
    if (!root || root.dataset.started) return;
    root.dataset.started = "1";
    // 13:15:2a: the page sends no referrer, so the token never leaves for another host.
    var ref = document.querySelector('meta[name="referrer"]');
    if (ref) ref.setAttribute("content", "no-referrer");
    var base = root.dataset.base;
    var video = q(root, ".watch-video");
    // the markup's `muted` is an attribute set by script, which never mutes; muted is what lets it start on its own
    video.defaultMuted = video.muted = true;
    var panel = q(root, ".watch-wait");
    var panelText = q(root, ".watch-wait-text");
    var statusLine = q(root, ".watch-status");
    var tap = q(root, ".watch-tap");
    var sw = q(root, ".watch-public-input");
    var note = q(root, ".watch-public-note");
    var st = null;
    var seenKey = null;
    var alive = function () { return document.body.contains(root); };
    var gone = function () {
      q(root, ".watch-frame").hidden = true;
      q(root, ".watch-controls").hidden = true;
      var p = q(root, ".watch-public");
      if (p) p.hidden = true;
      q(root, ".watch-gone").hidden = false;
      q(root, ".watch-names").textContent = "Nothing to watch here";
      statusLine.textContent = "";
    };

    // ------------------------------------------------------------ status and the words on the page (13:15:3c)
    function show(s) {
      st = s;
      q(root, ".watch-names").textContent = s.names[0] + " & " + s.names[1];
      q(root, ".watch-scene").textContent = s.scene;
      statusLine.textContent = s.voices_coming
        ? "The date, with voices, is on its way"
        : s.stream_ended
        ? "The date has ended. This link plays the whole date for 7 days."
        : s.ended
          ? "The date has ended; the last of it is being drawn."
          : s.lines > s.drawn_lines
            ? "Drawing what was just said"
            : s.turn + "'s turn";
      if (sw && s.you !== undefined) {
        sw.checked = s.you === "yes";
        var them = { yes: "said yes", no: "said no", not_asked: "has not answered" }[s.partner] || "has not answered";
        note.textContent = s.public
          ? "Public now, at " + location.host + "/live/" + s.date_id + ". Turn it off to stop it for everyone at once."
          : (s.you === "yes" ? "You said yes. " : "") + "Your date's other human " + them +
            ". It goes public only when you both say yes, and either of you can stop it at any moment.";
        sw.disabled = s.stream_ended;
      }
      q(root, ".watch-live").hidden = !!s.stream_ended; // 13:7:10b: nothing to jump to once it has ended
    }
    function waitWords() {
      if (!st || st.stream_ended) return "";
      // 13:4:4b: a voiced date is never shown captioned; until its voiced pictures exist it is on its way.
      if (st.voices_coming) return "The date, with voices, is on its way";
      if (st.lines > st.drawn_lines) {
        return st.names[(st.lines - 1) % 2] + " said something; it is being drawn";
      }
      if (st.ended) return "The date has ended; the last of it is being drawn";
      if (st.paused) return "Waiting for " + st.turn;
      return st.turn + " is thinking about what to say next";
    }

    var since = null;
    var nextStatus = 0;
    function poll() {
      if (!alive()) return;
      var after = st ? st.fragments : null;
      var url = base + "/status" + (after === null || (st && st.stream_ended) ? "" : "?after=" + after);
      var t0 = Date.now();
      fetch(url, { cache: "no-store", referrerPolicy: "no-referrer" })
        .then(function (r) {
          if (r.status === 404) { gone(); throw "gone"; }
          if (!r.ok) throw new Error("status " + r.status);
          return r.json();
        })
        .then(function (s) {
          // 13:4:4b: a new key, even after a stretch with no pictures, or pictures taken away, starts the page again.
          var keyChanged = (seenKey && s.key && s.key !== seenKey) || (initDone && !s.key);
          if (s.key) seenKey = s.key;
          show(s);
          if (keyChanged) { location.reload(); return; }
          feed();
          if (!s.stream_ended || frags.length < s.fragments) {
            setTimeout(poll, Math.max(0, POLL_MS - (Date.now() - t0)));
          }
        })
        .catch(function (e) {
          if (e !== "gone") setTimeout(poll, POLL_MS * 2);
        });
    }

    // ------------------------------------------------------------ the fragments (13:15:6a, 13:15:6f)
    var MS = window.ManagedMediaSource || window.MediaSource;
    // whether the fragments carry the date's sound (a voiced stream, 13:15:6i); the browser's own player is told by
    // the status instead
    var withSound = false;
    // 13:15:3e: the page keeps only a window of the date around the playhead and fetches whatever the playhead
    // needs, from the fragments' times in the playlist. A browser may drop buffered video whenever it likes (an
    // iPhone's ManagedMediaSource does), so what is appended is never taken to be all there is.
    var AHEAD = 30, BEHIND = 60;
    var ms = null, sb = null, opened = false, initDone = false;
    var frags = [], drawnEnd = 0, listEnded = false, busy = false, listBusy = false;
    var tried = {}; // when each fragment was last appended, so one the browser will not keep is not fetched in a loop
    // one change to the buffer, after any the browser is making itself
    function idle() {
      return new Promise(function (ok) {
        if (!sb.updating) return ok();
        var go = function () { sb.removeEventListener("updateend", go); ok(); };
        sb.addEventListener("updateend", go);
      });
    }
    function op(start) {
      return idle().then(function () { return new Promise(function (ok, bad) {
        var done = function () { sb.removeEventListener("updateend", done); sb.removeEventListener("error", fail); ok(); };
        var fail = function (e) { sb.removeEventListener("updateend", done); sb.removeEventListener("error", fail); bad(e); };
        sb.addEventListener("updateend", done);
        sb.addEventListener("error", fail);
        start();
      }); });
    }
    function append(buf) { return op(function () { sb.appendBuffer(buf); }); }
    function get(name) {
      return fetch(base + "/" + name, { cache: "no-store", referrerPolicy: "no-referrer" }).then(function (r) {
        if (!r.ok) throw new Error(name + ": " + r.status);
        return r.arrayBuffer();
      });
    }
    // whether a fragment's stretch of the date is in the buffer (its edges allowed a little slack: the picture
    // starts a frame or two in, and a voiced stream's sound and picture end a few ms apart)
    function covered(f) {
      var a = f.start + 0.15, z = f.end - 0.15;
      if (z <= a) a = z = (f.start + f.end) / 2;
      var b = video.buffered;
      for (var i = 0; i < b.length; i++) if (b.start(i) <= a + 0.01 && b.end(i) >= z - 0.01) return true;
      return false;
    }
    // how much is buffered from t on, without a gap
    function aheadOf(t) {
      var b = video.buffered;
      for (var i = 0; i < b.length; i++) if (b.start(i) <= t + 0.2 && b.end(i) > t) return b.end(i) - t;
      return 0;
    }
    // 13:7:10b: the native seek bar spans everything drawn so far, buffered or not (Media Source would say
    // Infinity); a duration below a buffered frame is refused, so it steps out a little until one is taken
    function setDuration() {
      if (!sb || ms.readyState !== "open" || sb.updating || !drawnEnd) return;
      if (ms.duration >= drawnEnd && ms.duration < drawnEnd + 1.5) return;
      [0, 0.05, 0.25, 1].some(function (pad) {
        try { ms.duration = drawnEnd + pad; return true; } catch (e) { return false; }
      });
    }
    // the playlist, asked again after each status answer
    function feed() {
      if (!MS || listBusy || !opened || !alive()) return;
      listBusy = true;
      fetch(base + "/live.m3u8", { cache: "no-store", referrerPolicy: "no-referrer" })
        .then(function (r) { if (!r.ok) throw new Error("playlist " + r.status); return r.text(); })
        .then(function (text) {
          var pl = parsePlaylist(text);
          frags = pl.segs;
          listEnded = pl.ended;
          drawnEnd = frags.length ? frags[frags.length - 1].end : 0;
          if (initDone || !pl.map) return;
          return get(pl.map).then(function (b) {
            if (!sb) {
              sb = ms.addSourceBuffer(codecOf(b));
              sb.addEventListener("bufferedchange", pump); // ManagedMediaSource says when it dropped something
            }
            withSound = soundIn(b);
            return append(b).then(function () { initDone = true; });
          });
        })
        .then(function () {
          setDuration();
          // 13:15:6c: the page opens at Live
          if (firstLive && initDone && frags.length) { firstLive = false; goLive(); }
          pump();
        })
        .catch(function (e) { console.warn("watch:", e); })
        .then(function () { listBusy = false; });
    }
    // one step at a time: the first fragment from the playhead on (to AHEAD) that is not buffered; else drop what
    // is more than BEHIND behind it; else, once the date is whole and its end is in, say so
    function pump() {
      if (!sb || !initDone || busy || sb.updating || !alive()) return;
      var t = video.currentTime, now = Date.now(), need = null;
      for (var i = 0; i < frags.length; i++) {
        var f = frags[i];
        if (f.end <= t) continue;
        if (f.start > t + AHEAD) break;
        if (!covered(f) && !(tried[f.name] && now - tried[f.name] < 5000)) { need = f; break; }
      }
      var b = video.buffered, cut = t - BEHIND, job = null;
      if (need) {
        job = get(need.name).then(append).then(function () { tried[need.name] = Date.now(); });
      } else if (b.length && b.start(0) < cut - 10) {
        job = op(function () { sb.remove(0, cut); });
      } else if (listEnded && frags.length && ms.readyState === "open" && covered(frags[frags.length - 1])) {
        setDuration();
        try { ms.endOfStream(); } catch (e) { console.warn("watch: end", e); }
        return;
      } else {
        setDuration();
        return;
      }
      busy = true;
      job.catch(function (e) { console.warn("watch:", e); }).then(function () { busy = false; setDuration(); pump(); });
    }
    var firstLive = true;
    // where what is drawn ends: the playlist's total here, the buffer's end in the browser's own HLS player
    function endOfDrawn() {
      if (MS) return drawnEnd;
      var b = video.buffered;
      return b.length ? b.end(b.length - 1) : 0;
    }
    function goLive() {
      video.currentTime = Math.max(0, endOfDrawn() - LIVE_BEHIND);
      video.play().catch(function () {});
      pump();
    }
    video.addEventListener("seeking", pump);
    if (MS) {
      ms = new MS();
      video.disableRemotePlayback = true;
      ms.addEventListener("sourceopen", function () { opened = true; feed(); });
      ms.addEventListener("startstreaming", pump);
      if (window.ManagedMediaSource && MS === window.ManagedMediaSource && "srcObject" in video) {
        video.srcObject = ms;
      } else {
        video.src = URL.createObjectURL(ms);
      }
    } else {
      // 13:15:6a: the browser's own HLS player.
      video.src = base + "/live.m3u8";
    }

    // ------------------------------------------------------------ the waiting panel (13:15:3a, 13:15:3d)
    var lastTime = -1;
    // 13:7:10b: a pause the viewer chose (not at the end of what is drawn) is kept; the page never plays over it.
    var userPaused = false;
    video.addEventListener("pause", function () {
      if (!video.ended && endOfDrawn() - video.currentTime > NEAR_END) userPaused = true;
    });
    video.addEventListener("play", function () { userPaused = false; touched(); });
    // unmuting through the native controls is a touch too
    video.addEventListener("volumechange", function () { if (!video.muted) touched(); });
    setInterval(function () {
      if (!alive()) return;
      var t = video.currentTime;
      // a playhead past what is drawn (some players run on with no data) goes back to the last frame, so no
      // line is skipped when the next fragments come
      var end = endOfDrawn();
      if (end && t > end + 0.1) video.currentTime = t = Math.max(0, end - 0.05);
      pump();
      var atEnd = end - t < NEAR_END || (!MS && video.readyState < 3);
      var moving = Math.abs(t - lastTime) > 0.05; // a stalled player still creeps a few ms
      lastTime = t;
      var waiting = st && !(st.stream_ended && (listEnded || !MS)) && atEnd && !moving;
      // 13:15:3b: under a voiced stream the song sounds only while the last frame is held
      if (gain && (withSound || (!MS && st && st.voiced))) {
        gain.gain.setTargetAtTime(waiting ? SONG_GAIN : 0, audio.currentTime, waiting ? 0.4 : 0.06);
      }
      if (waiting) {
        if (since === null) since = Date.now();
        if (Date.now() - since > WAIT_PANEL_MS) {
          panelText.textContent = waitWords();
          panel.hidden = !panelText.textContent;
        }
      } else {
        since = null;
        panel.hidden = true;
        if (video.paused && !userPaused && aheadOf(t) > 1) video.play().catch(function () {});
      }
    }, 250);

    // ------------------------------------------------------------ the song (13:15:3b)
    var audio = null, gain = null;
    function music() {
      video.muted = false; // the fragments' own sound, once a touch allows it (13:15:6i)
      if (audio) { if (audio.state === "suspended") audio.resume(); return; }
      var AC = window.AudioContext || window.webkitAudioContext;
      if (!AC) return;
      audio = new AC();
      gain = audio.createGain();
      gain.gain.value = withSound ? 0 : SONG_GAIN;
      gain.connect(audio.destination);
      fetch(base + "/song", { referrerPolicy: "no-referrer" })
        .then(function (r) { if (!r.ok) throw new Error("song " + r.status); return r.arrayBuffer(); })
        .then(function (b) { return new Promise(function (ok, bad) { audio.decodeAudioData(b, ok, bad); }); })
        .then(function (buf) {
          var src = audio.createBufferSource();
          src.buffer = buf;
          src.loop = true;
          src.connect(gain);
          src.start();
        })
        .catch(function (e) { console.warn("watch: no song", e); });
    }
    // 13:7:10b: playing or unmuting through the native controls counts as the touch of Tap to watch. A play
    // that autoplay started (muted, before any touch) does not: Tap to watch stays until a real one.
    function touched() {
      if (!navigator.userActivation || !navigator.userActivation.isActive) return;
      tap.hidden = true;
      music();
    }
    tap.addEventListener("click", function () {
      tap.hidden = true;
      music();
      video.play().catch(function () {});
    });
    q(root, ".watch-live").addEventListener("click", function () { music(); tap.hidden = true; goLive(); });
    q(root, ".watch-from-start").addEventListener("click", function () {
      music();
      tap.hidden = true;
      // 13:15:6c: the date's first fragment, fetched again if the browser dropped it (13:15:3e)
      var sk = video.seekable;
      video.currentTime = MS ? (frags.length ? frags[0].start : 0) : sk.length ? sk.start(0) : 0;
      video.play().catch(function () {});
      pump();
    });

    // ------------------------------------------------------------ the public switch (13:15:4c)
    if (sw) {
      sw.addEventListener("change", function () {
        sw.disabled = true;
        fetch(base + "/public", {
          method: "POST",
          headers: { "content-type": "application/json" },
          body: JSON.stringify({ public: sw.checked }),
          referrerPolicy: "no-referrer",
        })
          .then(function (r) { if (!r.ok) throw new Error("public " + r.status); return r.json(); })
          .then(function (s) { show(Object.assign({}, st || {}, s)); })
          .catch(function () { sw.checked = !sw.checked; })
          .then(function () { sw.disabled = false; });
      });
    }
    poll();
  }
  window.sdWatchStart = start;
  start();
})();

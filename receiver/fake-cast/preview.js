// Scenes for looking at the receiver page without a cast: shim.js loads this
// when the page is opened with ?preview=a (to e), and it plays the messages
// Tonearm would send. Covers and avatars are drawn here, so no network.
//   a  everything on: a Party, lyrics, five queued songs, four members
//   b  no Party, the queue on
//   c  lyrics off
//   d  cover and titles off
//   e  everything off except lyrics
(function () {
  // A real QR code for https://tonearm.eli-zac.dev/party/K7Q-M4P, as
  // Tonearm sends it: size, then size*size modules row by row.
  const QR = {
    size: 29,
    dark: '1111111000110000001100111111110000010100111011001101000001101110100101100100001010111011011101001100001100100101110110111010110001111111001011101100000100011111110110010000011111111010101010101010111111100000000000101100100000000000101010100011000111010000100101110110011101001110011100100100000111001100000000001110111110111011010111011011000000100000111011101111110111100101101110100000011100100001001001101100100101000000000010010111110100101000101011101101101011010011111100010101111001011011101000101111011101110011011010101111011010110011010001101001001010001011101100011010101001110111001001111111100000000000010011000100110001011111111110000101001101101011011100000100101100001101000110001011101010000000010011111000010111010001010001110010110111101110101101100000111001110011000001001100001010110110001011111110101010001101100111011',
  };

  function picture(hue, round) {
    const c = document.createElement('canvas');
    c.width = c.height = 240;
    const g = c.getContext('2d');
    const fill = g.createLinearGradient(0, 0, 240, 240);
    fill.addColorStop(0, 'hsl(' + hue + ' 70% 55%)');
    fill.addColorStop(1, 'hsl(' + ((hue + 60) % 360) + ' 70% 25%)');
    g.fillStyle = fill;
    g.fillRect(0, 0, 240, 240);
    g.fillStyle = 'rgba(255,255,255,0.25)';
    g.beginPath();
    g.arc(round ? 120 : 160, round ? 95 : 90, round ? 45 : 60, 0, 7);
    g.fill();
    if (round) g.fillRect(55, 160, 130, 80);
    return c.toDataURL('image/png');
  }

  const songs = [
    ['Guide Light', 'Wisp', 200],
    ['Neon Harbour', 'The Paper Kites', 20],
    ['Everlong Summer', 'Mara Quill and the Static', 120],
    ['Slow Motion Heart', 'Odessa Bright', 300],
    ['Tour of the Coast', 'Kitefin', 160],
    ['Lowlight', 'Hollow Pines', 60],
  ];
  const queue = (count, by) => ({
    type: 'QUEUE',
    songs: songs.slice(1, 1 + count).map(([title, artist, hue], i) => {
      const song = { id: 'q' + i, title, artist, cover: picture(hue) };
      if (by && i === 1) { song.added_by = 'Sam'; song.added_by_avatar = picture(30, true); }
      if (by && i === 3) song.added_by = 'Priya';
      return song;
    }),
  });

  const party = {
    type: 'PARTY',
    party: {
      name: "Eli's Party",
      code: 'K7Q-M4P',
      link: 'https://tonearm.eli-zac.dev/party/K7Q-M4P',
      qr: QR,
      members: [
        { name: 'Eli', avatar: picture(210, true), host: true },
        { name: 'Sam', avatar: picture(30, true) },
        { name: 'Priya' },
        { name: 'Jordan Ellsworth', avatar: picture(130, true) },
      ],
    },
  };

  const now = {
    type: 'NOW', id: 'now', title: songs[0][0], artist: songs[0][1], album: 'Pale Light',
    cover: picture(songs[0][2]), duration: 214, position: 62, paused: true,
  };

  const words = [
    'I kept the porch light on for you', 'Counting every car that passed', 'The night was long and the road was too',
    'But I never let it fade', 'Guide me home, guide me home', 'Through the quiet and the rain',
    'Guide me home, guide me home', 'Till I hear your voice again', 'The morning came in slowly',
    'Gold across the kitchen floor', 'And I knew that I was ready', 'Not to leave you anymore',
  ];
  const lyrics = {
    type: 'LYRICS', id: 'now',
    lines: words.map((text, i) => ({ start: 50000 + i * 4000, end: 53800 + i * 4000, text, syllables: [], background: '', translation: '', align: 0 })),
  };

  const show = (over) => ({ type: 'SCREEN', show: over });
  const scenes = {
    a: [show({}), party, queue(5, true)],
    b: [show({}), { type: 'PARTY', party: null }, queue(5, true)],
    c: [show({ lyrics: false }), party, queue(5, true)],
    d: [show({ cover: false, titles: false }), party, queue(5, true)],
    e: [show({ cover: false, titles: false, queue: false, qr: false, members: false }), party, queue(5, true)],
  };

  window.tonearmPreview = function (name, send) {
    send(now);
    send(lyrics);
    for (const message of scenes[name] || scenes.a) send(message);
  };
})();

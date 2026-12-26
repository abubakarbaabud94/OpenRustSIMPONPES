// Search, counts and copying on an attendance sheet. Without this script the
// whole list is there and can be sent all the same.
(() => {
  const form = document.getElementById('lembar');
  const search = document.getElementById('cari');
  const copy = document.getElementById('salin');
  const message = document.getElementById('pesan');
  const empty = document.getElementById('kosong');
  const people = [...form.querySelectorAll('.person')];
  const rooms = [...form.querySelectorAll('.room')];
  const mark = (person) => person.querySelector('input:checked')?.value ?? 'hadir';
  const AWAY = ['izin', 'sakit', 'haid', 'alpa'];

  function count() {
    const marks = people.map(mark);
    const away = marks.filter((item) => AWAY.includes(item)).length;
    const late = marks.filter((item) => item === 'masbuk').length;
    document.getElementById('hitungan').textContent =
      `Tidak hadir: ${away} dari ${people.length}` + (late ? ` · Masbuk: ${late}` : '');
    for (const room of rooms) {
      const gone = [...room.querySelectorAll('.person')].filter((p) => AWAY.includes(mark(p)));
      room.querySelector('.away').textContent = gone.length ? `${gone.length} tidak hadir` : '';
    }
  }

  let searching = false;
  function filter() {
    const wanted = search.value.trim().toLowerCase();
    if (wanted && !searching) {
      for (const room of rooms) room.dataset.open = room.open ? '1' : '';
    }
    for (const room of rooms) {
      let found = 0;
      for (const person of room.querySelectorAll('.person')) {
        person.hidden = !person.dataset.cari.includes(wanted);
        found += person.hidden ? 0 : 1;
      }
      room.hidden = found === 0;
      if (wanted) room.open = found > 0;
      else if (searching) room.open = room.dataset.open === '1';
    }
    searching = wanted !== '';
    empty.hidden = !searching || rooms.some((room) => !room.hidden);
  }

  form.addEventListener('change', count);
  search.addEventListener('input', filter);
  // Enter in the search box must not store the sheet.
  search.addEventListener('keydown', (event) => {
    if (event.key === 'Enter') event.preventDefault();
  });
  copy?.addEventListener('click', () => {
    let copied = 0;
    for (const person of people) {
      const before = person.dataset.salin;
      if (!before || mark(person) !== 'hadir') continue;
      person.querySelector(`input[value="${before}"]`).checked = true;
      copied += 1;
    }
    count();
    copy.textContent = copied
      ? `${copied} santri ditandai uzur, periksa lagi`
      : 'Tidak ada lagi yang perlu disalin';
  });
  const failed = (text) => () => {
    message.textContent = text;
  };
  form.addEventListener('htmx:beforeRequest', failed(''));
  form.addEventListener(
    'htmx:sendError',
    failed('Belum tersimpan: tidak tersambung ke server. Tandanya masih ada, coba Simpan lagi.'),
  );
  form.addEventListener(
    'htmx:responseError',
    failed('Belum tersimpan: server menolak. Tandanya masih ada, coba Simpan lagi.'),
  );

  if (people.length) document.getElementById('alat').hidden = false;
  count();
})();

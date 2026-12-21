const PALETTES = [
  { background: '#E7EDE3', skin: '#F2D0BA', hair: '#3B322B', shirt: '#4E6B50' },
  { background: '#F2E8D6', skin: '#E8BE9E', hair: '#1F1B18', shirt: '#B1772A' },
  { background: '#EFECE5', skin: '#F1D4BD', hair: '#59463A', shirt: '#3E3D39' },
] as const;

function paletteFor(seed: string) {
  let total = 0;
  for (const character of seed) {
    total += character.charCodeAt(0);
  }
  return PALETTES[total % PALETTES.length];
}

export default function EditorialAvatar({ seed }: { seed: string }) {
  const palette = paletteFor(seed);
  return (
    <span className="avatar" aria-hidden="true">
      <svg viewBox="0 0 40 40" width="38" height="38">
        <rect width="40" height="40" fill={palette.background} />
        <path
          d="M7 40c1.5-7.5 7-11 13-11s11.5 3.5 13 11"
          fill={palette.shirt}
        />
        <circle
          cx="20"
          cy="18"
          r="8"
          fill={palette.skin}
          stroke="#171716"
          strokeWidth="1.4"
        />
        <path
          d="M12 16.5c.8-5 4.1-8 8.3-8 3.4 0 6.4 1.9 7.7 5.6-2.7-1.6-5.8-2.4-9.1-2.4-2.6 0-4.9.9-6.9 2.7Z"
          fill={palette.hair}
        />
        <path
          d="M16 20.5c.8 1 1.9 1.5 3.2 1.5s2.4-.5 3.2-1.5"
          fill="none"
          stroke="#171716"
          strokeWidth="1.2"
          strokeLinecap="round"
        />
        <circle cx="17" cy="18" r="1" fill="#171716" />
        <circle cx="23" cy="18" r="1" fill="#171716" />
      </svg>
    </span>
  );
}

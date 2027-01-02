import { useId } from "react";
import { cloud, film, music, photos, pot, vault, type Look } from "../art";
import { Shapes } from "../ui";

export type State = "asleep" | "awake" | "home";
type Coat = { fur: string; dark: string; light: string };
type Pet = { state: State; coat: Coat; where: string };

const ink = "#26201C";
const pink = "#F58E8E";
const line = { fill: "none", strokeLinecap: "round", strokeLinejoin: "round" } as const;
const heart = "M0 7C-15 -4 -9 -16 0 -9C9 -16 15 -4 0 7Z";

const ginger: Coat = { fur: "#F4A95C", dark: "#DB8338", light: "#FFEBD3" };
const grey: Coat = { fur: "#A9B9BF", dark: "#7F929A", light: "#F4F8F8" };
const brown: Coat = { fur: "#B57A4C", dark: "#74482A", light: "#FFF3E0" };

const stars = [
  [70, 90], [150, 210], [90, 330], [250, 60], [268, 150], [540, 50], [700, 120],
  [640, 230], [735, 300], [590, 170], [190, 120], [560, 236], [30, 200], [770, 60],
  [-70, 120], [-130, 270], [-240, 70], [-330, 200], [870, 180], [930, 320], [1020, 90], [1130, 220],
];
const flowers: [x: number, y: number, colour: string][] = [
  [92, 856, "#FFF6E6"],
  [150, 820, "#FFD27A"],
  [188, 846, "#F7A7A0"],
  [236, 818, "#FFF6E6"],
  [648, 862, "#FFD27A"],
  [706, 800, "#FFF6E6"],
  [742, 846, "#F7A7A0"],
];
/** From the door down. Each is turned towards the one above it, because that is where it goes. */
const stones = [[400, 808, 0], [397, 838, 5], [392, 867, 10], [398, 897, -12], [404, 926, -12]];

const Eyes = ({ state }: { state: State }) =>
  state === "awake" ? (
    <g className="eyes">
      {[-17.5, 17.5].map((x) => (
        <g key={x} transform={`translate(${x} -82)`} fill="#fff">
          <circle r="10" fill={ink} />
          <circle cx="3.5" cy="-4" r="3.6" />
          <circle cx="-2.5" cy="4" r="1.8" />
        </g>
      ))}
    </g>
  ) : (
    <path d={state === "asleep" ? "M-26 -82q8.5 7 17 0M9 -82q8.5 7 17 0" : "M-26 -79q8.5 -11 17 0M9 -79q8.5 -11 17 0"} {...line} stroke={ink} strokeWidth="4" />
  );

const Kitten = ({ state, coat: { fur, dark, light }, where }: Pet) => (
  <g className={"pet " + where}>
    <path className="tail" d="M22 -9C62 -4 66 -44 46 -56" {...line} stroke={fur} strokeWidth="14" />
    <path d="M-31 0C-40 -34 -24 -62 0 -62S40 -34 31 0Q0 7 -31 0Z" fill={fur} />
    <g fill={light}>
      <ellipse cy="-22" rx="18" ry="22" />
      <ellipse cx="-14" cy="-3" rx="12" ry="8" />
      <ellipse cx="14" cy="-3" rx="12" ry="8" />
    </g>
    <g className="head">
      <path d="M-37 -94L-33 -122L-12 -109ZM37 -94L33 -122L12 -109Z" fill={fur} stroke={fur} strokeWidth="6" strokeLinejoin="round" />
      <path d="M-32 -101L-30 -115L-19 -108ZM32 -101L30 -115L19 -108Z" fill="#F7A7A0" />
      <ellipse cy="-80" rx="44" ry="35" fill={fur} />
      <path d="M-10 -112V-103M0 -114V-101M10 -112V-103M-43 -84h9M43 -84h-9" {...line} stroke={dark} strokeWidth="5" />
      <ellipse cy="-67" rx="17" ry="12" fill={light} />
      <g fill={pink} opacity=".55">
        <ellipse cx="-31" cy="-69" rx="7.5" ry="5" />
        <ellipse cx="31" cy="-69" rx="7.5" ry="5" />
      </g>
      <Eyes state={state} />
      <path d="M-4.5 -74h9L0 -69Z" fill="#EE7F80" stroke="#EE7F80" strokeWidth="2" strokeLinejoin="round" />
      <path d="M0 -68q-5 7 -10 2M0 -68q5 7 10 2" {...line} stroke={ink} strokeWidth="2.6" />
    </g>
  </g>
);

const Puppy = ({ state, coat: { fur, dark, light }, where }: Pet) => (
  <g className={"pet puppy " + where}>
    <path className="tail" d="M24 -12C42 -14 52 -28 54 -46" {...line} stroke={fur} strokeWidth="13" />
    <path d="M-32 0C-41 -34 -25 -62 0 -62S41 -34 32 0Q0 7 -32 0Z" fill={fur} />
    <g fill={light}>
      <ellipse cy="-22" rx="19" ry="22" />
      <ellipse cx="-15" cy="-3" rx="13" ry="8.5" />
      <ellipse cx="15" cy="-3" rx="13" ry="8.5" />
    </g>
    <path d="M-24 -46Q0 -32 24 -46" {...line} stroke="#E5533D" strokeWidth="8" />
    <circle cy="-34" r="6.5" fill="#FFC45C" />
    <g className="head">
      <ellipse cy="-82" rx="43" ry="35" fill={fur} />
      <path d="M-7 -116Q0 -119 7 -116C5 -100 9 -88 22 -76C30 -62 16 -49 0 -49S-30 -62 -22 -76C-9 -88 -5 -100 -7 -116Z" fill={light} />
      <path
        d="M-22 -114C-46 -120 -64 -94 -60 -66C-58 -50 -43 -50 -39 -64C-36 -80 -32 -92 -22 -114ZM22 -114C46 -120 64 -94 60 -66C58 -50 43 -50 39 -64C36 -80 32 -92 22 -114Z"
        fill={dark}
      />
      <g fill={pink} opacity=".6">
        <ellipse cx="-29" cy="-67" rx="7" ry="4.5" />
        <ellipse cx="29" cy="-67" rx="7" ry="4.5" />
      </g>
      <Eyes state={state} />
      {state === "home" && <path d="M-6 -62H6V-54Q6 -47 0 -47T-6 -54Z" fill="#F27D86" />}
      <ellipse cy="-73" rx="8" ry="5.5" fill={ink} />
      <ellipse cx="-2.5" cy="-75" rx="2.4" ry="1.4" fill="#fff" opacity=".7" />
      <path d="M0 -68V-64M0 -64q-6 6 -11 0M0 -64q6 6 11 0" {...line} stroke={ink} strokeWidth="2.6" />
    </g>
  </g>
);

/** An app. The glow lies over the dark window, so that it only has to fade in. */
function Window({ look, x, y }: { look: Look; x: number; y: number }) {
  const app = (
    <g transform="scale(.88)">
      <Shapes look={look} />
    </g>
  );
  return (
    <g transform={`translate(${x} ${y})`}>
      <rect width="88" height="88" rx="20" fill="var(--glass)" />
      <g opacity=".34">{app}</g>
      <g className="glow">
        <rect x="-9" y="-9" width="106" height="106" rx="28" fill="var(--light)" opacity=".5" />
        <rect width="88" height="88" rx="20" fill={look.tile} />
        {app}
      </g>
    </g>
  );
}

const Tree = ({ x, y, size }: { x: number; y: number; size: number }) => (
  <g transform={`translate(${x} ${y}) scale(${size})`}>
    <path d="M-7 150V30h14v120z" fill="var(--near)" />
    <ellipse rx="52" ry="68" fill="var(--near)" />
    <ellipse cx="16" cy="-14" rx="30" ry="44" fill="var(--mid)" opacity=".55" />
  </g>
);

/**
 * A home whose windows are the apps, with Trine's three dots above it. Two kittens and a puppy look after it.
 * The land goes on to the left and right of the view box, for a place that is wider.
 */
export function Scene({ state }: { state: State }) {
  const [sky, attic] = [useId(), useId()];
  return (
    <svg className={"scene is-" + state} aria-hidden viewBox="0 0 800 900">
      <linearGradient id={sky} x2="0" y2="1">
        <stop stopColor="var(--sky)" />
        <stop offset=".72" stopColor="var(--dusk)" />
      </linearGradient>
      <rect x="-500" width="1800" height="900" fill={`url(#${sky})`} />
      <g fill="var(--star)">
        {stars.map(([x, y], i) => (
          <circle key={i} cx={x} cy={y} r={1.6 + (i % 3)} opacity={0.45 + (i % 3) * 0.2} />
        ))}
        <path d="M400 78L322 196H478Z" fill="none" stroke="var(--star)" strokeWidth="2" opacity=".5" />
        <circle cx="400" cy="78" r="17" opacity=".8" />
        <circle cx="322" cy="196" r="17" />
        <circle cx="478" cy="196" r="17" />
      </g>

      <path d="M-500 500C-330 430 -80 620 0 560C120 470 250 520 380 540S640 440 800 530C900 586 1100 430 1300 520V900H-500Z" fill="var(--far)" />
      <path d="M-500 610C-330 540 -100 716 0 660C160 570 300 640 430 650S690 570 800 640C890 697 1130 560 1300 640V900H-500Z" fill="var(--mid)" />
      <Tree x={-155} y={655} size={0.75} />
      <Tree x={99} y={610} size={1} />
      <Tree x={706} y={636} size={0.8} />
      <Tree x={925} y={630} size={0.95} />
      <path d="M-500 790C-300 740 -90 805 0 770C180 700 560 700 800 775C900 806 1100 740 1300 790V900H-500Z" fill="var(--near)" />

      <path d="M236 262h46v104h-46z" fill="var(--roof2)" />
      {state === "home" && (
        <g className="hearts" fill={pink}>
          <path d={heart} transform="translate(259 236) scale(1.5)" />
          <path d={heart} transform="translate(284 196) scale(1.1)" />
          <path d={heart} transform="translate(250 162) scale(.8)" />
        </g>
      )}
      <path d="M196 424L400 262L604 424V792H196Z" fill="var(--wall)" />
      <path d="M196 430H604V446H232V792H196Z" fill="var(--shade)" />
      <path d="M400 236L648 440L630 462L400 274Z" fill="var(--roof)" stroke="var(--roof)" strokeWidth="16" strokeLinejoin="round" />
      <path d="M400 236L152 440L170 462L400 274Z" fill="var(--roof2)" stroke="var(--roof2)" strokeWidth="16" strokeLinejoin="round" />
      {state === "asleep" && (
        <g className="snore" fill="var(--star)">
          {["translate(589 252) scale(1.3)", "translate(611 226) scale(1.7)", "translate(639 194) scale(2.2)"].map((at) => (
            <path key={at} d="M0 0V-2.4L6 -8.6H.3V-11H9.6V-8.6L3.6 -2.4H9.8V0Z" transform={at} />
          ))}
        </g>
      )}
      <g transform="translate(534 352) scale(.98)">
        <Kitten state={state} coat={ginger} where="roof" />
      </g>

      <clipPath id={attic}>
        <circle cx="400" cy="384" r="45" />
      </clipPath>
      <circle cx="400" cy="384" r="45" fill="var(--glass)" />
      <circle className="glow lamp" cx="400" cy="384" r="45" fill="var(--light)" />
      <g clipPath={`url(#${attic})`}>
        <g transform="translate(400 449) scale(.8)">
          <Kitten state={state} coat={grey} where="attic" />
        </g>
      </g>
      <circle cx="400" cy="384" r="47" fill="none" stroke="var(--roof)" strokeWidth="8" />
      <g className="windows">
        {[photos, film, vault, music, cloud, pot].map((look, i) => (
          <Window key={i} look={look} x={238 + (i % 3) * 118} y={462 + Math.floor(i / 3) * 112} />
        ))}
      </g>

      <path d="M340 792H460L520 900H280Z" fill="var(--light)" opacity=".2" />
      {stones.map(([x, y, turn]) => (
        <g key={y} transform={`translate(${x} ${y}) rotate(${turn})`}>
          <circle className="stone" r="5.5" fill="var(--path)" />
        </g>
      ))}
      <path d="M362 796V736a38 38 0 0 1 76 0V796Z" fill="var(--roof)" />
      <circle cx="424" cy="762" r="4.5" fill="var(--light)" />
      <path d={heart} transform="translate(400 738) scale(1.15)" fill="var(--light)" />
      {flowers.map(([x, y, colour]) => (
        <g key={x} transform={`translate(${x} ${y})`} fill={colour}>
          <circle cx="-5" r="5" />
          <circle cx="5" r="5" />
          <circle cy="-5" r="5" />
          <circle cy="5" r="5" />
          <circle r="3.5" fill="#C4562B" />
        </g>
      ))}
      <g transform="translate(516 812) scale(.98)">
        <Puppy state={state} coat={brown} where="door" />
      </g>
      <g className="ball">
        <circle cx="606" cy="798" r="19" fill="#FFC45C" />
        <path d="M590 788Q606 800 590 809M622 788Q606 800 622 809" {...line} stroke="#FFF3E0" strokeWidth="3.5" />
      </g>
    </svg>
  );
}

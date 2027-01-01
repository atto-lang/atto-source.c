/// Render a number like Java's Double.toString, which is how Atto prints a
/// `double`. Built on JavaScript's own shortest digits, so it shares no code
/// with runtime/atto_rt.c.
export function javaDouble(v) {
  if (Number.isNaN(v)) return 'NaN';
  const sign = v < 0 || Object.is(v, -0) ? '-' : '';
  const a = Math.abs(v);
  if (a === Infinity) return `${sign}Infinity`;
  if (a === 0) return `${sign}0.0`;
  let text = a.toExponential();
  // Java picks the closest of the two-digit decimals when one digit would do.
  if (!text.includes('.') && Number(a.toExponential(1)) === a) text = a.toExponential(1);
  const [mantissa, exponent] = text.split('e');
  const [whole, fraction = '0'] = mantissa.split('.');
  const e = Number(exponent);
  if (e < -3 || e >= 7) return `${sign}${whole}.${fraction}E${e}`;
  const digits = whole + (fraction === '0' ? '' : fraction);
  if (e < 0) return `${sign}0.${'0'.repeat(-e - 1)}${digits}`;
  return `${sign}${digits.slice(0, e + 1).padEnd(e + 1, '0')}.${digits.slice(e + 1) || '0'}`;
}

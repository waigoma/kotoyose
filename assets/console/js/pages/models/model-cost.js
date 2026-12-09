// Price thresholds from Cost::from_output_price (USD per million output tokens).
const OUTPUT_PRICE_LIMITS = [1, 5, 15, 30, Infinity];

export function automaticCostLabel(outputPrice) {
  if (!Number.isFinite(outputPrice) || outputPrice < 0) return "Auto";
  const tier = OUTPUT_PRICE_LIMITS.findIndex((limit) => outputPrice <= limit) + 1;
  return `${"$".repeat(tier)} (auto)`;
}

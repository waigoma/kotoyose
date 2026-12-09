// Price thresholds from Cost::from_output_price (USD per million output tokens).
const OUTPUT_PRICE_LIMITS = [1, 5, 15, 30, Infinity];

export function automaticCostLabel(outputPrice, fallbackTier = null) {
  const tier = Number.isFinite(outputPrice) && outputPrice >= 0
    ? OUTPUT_PRICE_LIMITS.findIndex((limit) => outputPrice <= limit) + 1
    : fallbackTier;
  return tier ? `${"$".repeat(tier)} (auto)` : "Auto";
}

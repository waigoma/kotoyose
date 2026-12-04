use crate::{Alias, Compose};
use serde::{
    Deserialize, Deserializer, Serialize, Serializer,
    de::{DeserializeSeed, Error, IntoDeserializer, MapAccess, SeqAccess, Visitor, value},
};

pub(crate) const MIXED_FIELDS: &str = "alias compose cannot be mixed with flat fields";

#[derive(Serialize)]
struct ComposeAliasRef<'a> {
    compose: &'a Compose,
    #[serde(skip_serializing_if = "Option::is_none")]
    description: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    timeout_seconds: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    fixed_conversation_key: Option<&'a str>,
}

impl Serialize for Alias {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match &self.compose {
            Some(compose) => ComposeAliasRef {
                compose,
                description: self.description.as_deref(),
                timeout_seconds: self.timeout_seconds,
                fixed_conversation_key: self.fixed_conversation_key.as_deref(),
            }
            .serialize(serializer),
            None => Alias::serialize(self, serializer),
        }
    }
}

impl<'de> Deserialize<'de> for Alias {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        deserializer.deserialize_struct("Alias", &[], AliasVisitor)
    }
}

struct AliasVisitor;

impl<'de> Visitor<'de> for AliasVisitor {
    type Value = Alias;

    fn expecting(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("an alias map")
    }

    fn visit_map<M: MapAccess<'de>>(self, map: M) -> Result<Alias, M::Error> {
        let mut fields = AliasFields {
            map,
            compose: None,
            has_flat_field: false,
        };
        let mut alias = Alias::deserialize(value::MapAccessDeserializer::new(&mut fields))?;
        alias.compose = fields.compose;
        Ok(alias)
    }

    fn visit_seq<S: SeqAccess<'de>>(self, seq: S) -> Result<Alias, S::Error> {
        Alias::deserialize(value::SeqAccessDeserializer::new(seq))
    }
}

// フィールド値は元のデシリアライザーで読み、flat 形式の型変換と重複検査を保つ。
struct AliasFields<M> {
    map: M,
    compose: Option<Compose>,
    has_flat_field: bool,
}

impl<'de, M: MapAccess<'de>> MapAccess<'de> for AliasFields<M> {
    type Error = M::Error;

    fn next_key_seed<K: DeserializeSeed<'de>>(
        &mut self,
        seed: K,
    ) -> Result<Option<K::Value>, M::Error> {
        while let Some(key) = self.map.next_key::<String>()? {
            match key.as_str() {
                "compose" => {
                    if self.has_flat_field {
                        return Err(M::Error::custom(MIXED_FIELDS));
                    }
                    if self.compose.is_some() {
                        return Err(M::Error::duplicate_field("compose"));
                    }
                    self.compose = Some(self.map.next_value()?);
                }
                "description" | "timeout_seconds" | "fixed_conversation_key" => {
                    return seed.deserialize(key.into_deserializer()).map(Some);
                }
                _ => {
                    let field = seed.deserialize(key.into_deserializer())?;
                    if self.compose.is_some() {
                        return Err(M::Error::custom(MIXED_FIELDS));
                    }
                    self.has_flat_field = true;
                    return Ok(Some(field));
                }
            }
        }
        Ok(None)
    }

    fn next_value_seed<V: DeserializeSeed<'de>>(&mut self, seed: V) -> Result<V::Value, M::Error> {
        self.map.next_value_seed(seed)
    }
}

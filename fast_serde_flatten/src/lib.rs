use std::{
    borrow::Cow,
    collections::{BTreeMap, HashMap},
    fmt,
    hash::BuildHasher,
    marker::PhantomData,
};

use serde::de::{self, Deserialize, DeserializeOwned, Deserializer, MapAccess, Visitor};

pub use fast_serde_flatten_derive::FastDeserialize;
#[doc(hidden)]
pub use serde;

pub trait FlatBuilder: Default {
    type Output;

    fn try_key<'de, A: MapAccess<'de>>(
        &mut self,
        key: &str,
        map: &mut A,
    ) -> Result<bool, A::Error>;

    fn finish<E: de::Error>(self) -> Result<Self::Output, E>;
}

pub trait FlatDeserialize: Sized {
    type Builder: FlatBuilder<Output = Self>;
}

pub struct Key<'de>(pub Cow<'de, str>);

impl<'de> Deserialize<'de> for Key<'de> {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct V;
        impl<'de> Visitor<'de> for V {
            type Value = Key<'de>;
            fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
                f.write_str("a string key")
            }
            fn visit_borrowed_str<E>(self, v: &'de str) -> Result<Key<'de>, E> {
                Ok(Key(Cow::Borrowed(v)))
            }
            fn visit_str<E>(self, v: &str) -> Result<Key<'de>, E> {
                Ok(Key(Cow::Owned(v.to_owned())))
            }
            fn visit_string<E>(self, v: String) -> Result<Key<'de>, E> {
                Ok(Key(Cow::Owned(v)))
            }
        }
        d.deserialize_str(V)
    }
}

#[doc(hidden)]
pub fn deserialize_struct<'de, D, S>(
    d: D,
    name: &'static str,
    deny_unknown: Option<&'static [&'static str]>,
) -> Result<S, D::Error>
where
    D: Deserializer<'de>,
    S: FlatDeserialize,
{
    struct V<S>(&'static str, Option<&'static [&'static str]>, PhantomData<S>);
    impl<'de, S: FlatDeserialize> Visitor<'de> for V<S> {
        type Value = S;
        fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
            write!(f, "struct {}", self.0)
        }
        fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<S, A::Error> {
            let mut b = S::Builder::default();
            while let Some(Key(key)) = map.next_key::<Key>()? {
                if !b.try_key(&key, &mut map)? {
                    if let Some(fields) = self.1 {
                        return Err(de::Error::unknown_field(&key, fields));
                    }
                    map.next_value::<de::IgnoredAny>()?;
                }
            }
            b.finish()
        }
    }
    d.deserialize_map(V::<S>(name, deny_unknown, PhantomData))
}

#[doc(hidden)]
pub fn missing_field<'de, T: Deserialize<'de>, E: de::Error>(name: &'static str) -> Result<T, E> {
    struct Missing<E>(&'static str, PhantomData<E>);
    impl<'de, E: de::Error> Deserializer<'de> for Missing<E> {
        type Error = E;
        fn deserialize_any<V: Visitor<'de>>(self, _: V) -> Result<V::Value, E> {
            Err(E::missing_field(self.0))
        }
        fn deserialize_option<V: Visitor<'de>>(self, v: V) -> Result<V::Value, E> {
            v.visit_none()
        }
        serde::forward_to_deserialize_any! {
            bool i8 i16 i32 i64 i128 u8 u16 u32 u64 u128 f32 f64 char str string
            bytes byte_buf unit unit_struct newtype_struct seq tuple tuple_struct
            map struct enum identifier ignored_any
        }
    }
    T::deserialize(Missing(name, PhantomData))
}

pub trait CatchAll: Default {
    type Value: DeserializeOwned;
    fn put(&mut self, k: String, v: Self::Value);
}

#[derive(Default)]
pub struct CatchAllBuilder<M>(M);

impl<M: CatchAll> FlatBuilder for CatchAllBuilder<M> {
    type Output = M;
    fn try_key<'de, A: MapAccess<'de>>(&mut self, key: &str, map: &mut A) -> Result<bool, A::Error> {
        let v = map.next_value::<M::Value>()?;
        self.0.put(key.to_owned(), v);
        Ok(true)
    }
    fn finish<E: de::Error>(self) -> Result<M, E> {
        Ok(self.0)
    }
}

#[cfg(feature = "serde_json")]
impl CatchAll for serde_json::Map<String, serde_json::Value> {
    type Value = serde_json::Value;
    fn put(&mut self, k: String, v: Self::Value) {
        self.insert(k, v);
    }
}
#[cfg(feature = "serde_json")]
impl FlatDeserialize for serde_json::Map<String, serde_json::Value> {
    type Builder = CatchAllBuilder<Self>;
}

impl<V: DeserializeOwned, S: BuildHasher + Default> CatchAll for HashMap<String, V, S> {
    type Value = V;
    fn put(&mut self, k: String, v: V) {
        self.insert(k, v);
    }
}
impl<V: DeserializeOwned, S: BuildHasher + Default> FlatDeserialize for HashMap<String, V, S> {
    type Builder = CatchAllBuilder<Self>;
}

impl<V: DeserializeOwned> CatchAll for BTreeMap<String, V> {
    type Value = V;
    fn put(&mut self, k: String, v: V) {
        self.insert(k, v);
    }
}
impl<V: DeserializeOwned> FlatDeserialize for BTreeMap<String, V> {
    type Builder = CatchAllBuilder<Self>;
}

#[derive(Default)]
pub struct OptionBuilder<B>(B);

impl<B: FlatBuilder> FlatBuilder for OptionBuilder<B> {
    type Output = Option<B::Output>;
    fn try_key<'de, A: MapAccess<'de>>(&mut self, key: &str, map: &mut A) -> Result<bool, A::Error> {
        self.0.try_key(key, map)
    }
    fn finish<E: de::Error>(self) -> Result<Self::Output, E> {
        Ok(self.0.finish::<E>().ok())
    }
}
impl<T: FlatDeserialize> FlatDeserialize for Option<T> {
    type Builder = OptionBuilder<T::Builder>;
}
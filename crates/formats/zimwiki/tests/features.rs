//! Each feature gates the API that it names. Only a run with
//! `--no-default-features` and some of the features tells whether it does.

macro_rules! gates {
    ($($test:ident: $api:ident, $feature:literal;)*) => {$(
        #[test]
        fn $test() {
            use rescribe_format_api::$api as Api;

            struct Probe<T>(std::marker::PhantomData<T>);

            impl<T: Api> Probe<T> {
                #[allow(dead_code)]
                fn is_implemented(&self) -> bool {
                    true
                }
            }

            /// Used if `Probe` has no such method itself.
            #[allow(dead_code)]
            trait Missing {
                fn is_implemented(&self) -> bool {
                    false
                }
            }

            impl<T> Missing for Probe<T> {}

            let probe = Probe::<zimwiki::ZimwikiDoc>(std::marker::PhantomData);
            assert_eq!(probe.is_implemented(), cfg!(feature = $feature));
        }
    )*};
}

gates! {
    parse: Parse, "reader-ast";
    events: Events, "reader-streaming";
    streaming_parse: StreamingParse, "reader-batch";
    emit: Emit, "writer-builder";
    streaming_write: StreamingWrite, "writer-streaming";
}

//! `flash.net.URLLoader` native function definitions

use crate::avm2::activation::Activation;
use crate::avm2::error::make_error_2146;
use crate::avm2::function::FunctionArgs;
use crate::avm2::globals::flash::display::loader::request_from_url_request;
use crate::avm2::parameters::ParametersExt;
use crate::avm2::value::Value;
use crate::avm2::{Error, Object};
use crate::config::NetworkingAccessMode;

/// Native function definition for `URLLoader.load`
pub fn load<'gc>(
    activation: &mut Activation<'_, 'gc>,
    this: Value<'gc>,
    args: FunctionArgs<'_, 'gc>,
) -> Result<Value<'gc>, Error<'gc>> {
    let this = this.as_object().unwrap();

    let request = args.get_object(activation, 0, "request")?;

    // In Flash URLLoader seems to be implemented with URLStream, in Ruffle
    // it's the reverse.
    if activation.context.allow_networking == NetworkingAccessMode::None {
        return Err(make_error_2146(activation, "URLStream.load"));
    }

    spawn_fetch(activation, this, request)
}

/// Native function definition for URLLoader.close.
pub fn close<'gc>(
    activation: &mut Activation<'_, 'gc>,
    this: Value<'gc>,
    _args: FunctionArgs<'_, 'gc>,
) -> Result<Value<'gc>, Error<'gc>> {
    let target = this.as_object().unwrap();
    // Cancelling with no active load (never loaded, already cancelled, or
    // retired just before the terminal event was dispatched) is a no-op:
    // closing an idle URLLoader, including from inside a complete/error
    // handler, must not throw. The load manager retires a finished load
    // before dispatching its terminal event, so an active-entry check
    // cannot distinguish "just completed" from "never loaded" here.
    let _ = activation.context.load_manager.cancel_url_loader(target);
    Ok(Value::Undefined)
}

fn spawn_fetch<'gc>(
    activation: &mut Activation<'_, 'gc>,
    loader_object: Object<'gc>,
    url_request: Object<'gc>,
) -> Result<Value<'gc>, Error<'gc>> {
    let request = request_from_url_request(activation, url_request)?;

    let future = crate::loader::load_data_into_url_loader(
        activation.context,
        loader_object.as_script_object().unwrap(),
        request,
    );
    activation.context.navigator.spawn_future(future);
    Ok(Value::Undefined)
}

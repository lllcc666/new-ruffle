package flash.net {
    import __ruffle__.stub_constructor;
    import __ruffle__.stub_getter;
    import __ruffle__.stub_setter;

    import flash.events.Event;
    import flash.events.EventDispatcher;
    import flash.utils.Endian;
    import flash.utils.IDataInput;
    import flash.utils.ByteArray;
    import flash.events.Event;
    import flash.events.HTTPStatusEvent;
    import flash.events.IOErrorEvent;
    import flash.events.ProgressEvent;
    import flash.events.SecurityErrorEvent;
    import flash.errors.EOFError;

    public class URLStream extends EventDispatcher implements IDataInput {
        private var _endian:String = Endian.BIG_ENDIAN;
        private var _connected:Boolean = false;
        private var _loading:Boolean = false;

        // FIXME - we currently implement `URLStream` using a `URLLoader`,
        // which means that content can't actually be "streamed" (it becomes
        // available all at once when the entire download finishes).
        // We should write an actual "streaming" implementation that exposes
        // content as it comes in over the network, but this will require changes
        // to `NavigatorBackend`. See https://github.com/ruffle-rs/ruffle/pull/11046
        private var _loader:URLLoader = new URLLoader();

        public function URLStream() {
            stub_constructor("flash.net.URLStream", "streaming support");

            this._loader.dataFormat = URLLoaderDataFormat.BINARY;
            this._loader.buffered = true;
            var self = this;

            this._loader.addEventListener(Event.OPEN, function(e:*):void {
                self.dispatchEvent(new Event(Event.OPEN));
            });
            this._loader.addEventListener(Event.COMPLETE, function(e:*):void {
                self._loading = false;
                if (self._loader.data) {
                    self._loader.data.endian = self._endian;
                }
                self.dispatchEvent(new Event(Event.COMPLETE));
            });
            this._loader.addEventListener(IOErrorEvent.IO_ERROR, function(e:*):void {
                self._loading = false;
                self.dispatchEvent(new IOErrorEvent(IOErrorEvent.IO_ERROR));
            });
            this._loader.addEventListener(SecurityErrorEvent.SECURITY_ERROR, function(e:*):void {
                self._loading = false;
                self.dispatchEvent(new SecurityErrorEvent(SecurityErrorEvent.SECURITY_ERROR));
            });
            this._loader.addEventListener(ProgressEvent.PROGRESS, function(e:*):void {
                if (self._loader.data) {
                    self._loader.data.endian = self._endian;
                }
                self.dispatchEvent(new ProgressEvent(ProgressEvent.PROGRESS, false, false, e.bytesLoaded, e.bytesTotal));
            });
            this._loader.addEventListener(HTTPStatusEvent.HTTP_STATUS, function(e:*):void {
                self.dispatchEvent(new HTTPStatusEvent(HTTPStatusEvent.HTTP_STATUS, false, false, e.status, e.redirected));
            });
        }

        public function get bytesAvailable():uint {
            if (this._loader.data) {
                return this._loader.data.bytesAvailable;
            }
            return 0;
        }

        public function get connected():Boolean {
            return _connected;
        }

        public function get endian():String {
            return _endian;
        }

        public function set endian(value:String):void {
            if (value === Endian.BIG_ENDIAN || value === Endian.LITTLE_ENDIAN) {
                this._endian = value;
                if (this._loader.data) {
                    this._loader.data.endian = value;
                }
            } else {
                throw new ArgumentError("Error #2008: Parameter endian must be one of the accepted values.", 2008);
            }
        }

        public function load(request:URLRequest):void {
            // Drop any buffer from a previous load so reads during this
            // load cannot observe stale bytes from the earlier stream.
            this._loader.data = null;
            this._loader.load(request);
            this._loading = true;
            this._connected = true;
        }

        public function close():void {
            // A completed buffer can be closed even though no native load remains.
            if (this._loading) {
                this._loader.close();
                this._loading = false;
            }
            this._connected = false;
        }

        private function dataOrThrow():ByteArray {
            var data:ByteArray = this._loader.data as ByteArray;
            if (data == null) {
                throw new EOFError("Error #2030: End of file was encountered.", 2030);
            }
            return data;
        }

        public function get objectEncoding():uint {
            stub_getter("flash.net.URLStream", "objectEncoding");
            return 0;
        }
        public function set objectEncoding(value:uint):void {
            stub_setter("flash.net.URLStream", "objectEncoding");
        }

        public function readBoolean():Boolean {
            return this.dataOrThrow().readBoolean();
        }

        public function readByte():int {
            return this.dataOrThrow().readByte();
        }

        public function readBytes(bytes:ByteArray, offset:uint = 0, length:uint = 0):void {
            this.dataOrThrow().readBytes(bytes, offset, length);
        }

        public function readDouble():Number {
            return this.dataOrThrow().readDouble();
        }

        public function readFloat():Number {
            return this.dataOrThrow().readFloat();
        }

        public function readInt():int {
            return this.dataOrThrow().readInt();
        }

        public function readMultiByte(length:uint, charSet:String):String {
            return this.dataOrThrow().readMultiByte(length, charSet);
        }

        public function readObject():* {
            return this.dataOrThrow().readObject();
        }

        public function readShort():int {
            return this.dataOrThrow().readShort();
        }

        public function readUnsignedByte():uint {
            return this.dataOrThrow().readUnsignedByte();
        }

        public function readUnsignedInt():uint {
            return this.dataOrThrow().readUnsignedInt();
        }

        public function readUnsignedShort():uint {
            return this.dataOrThrow().readUnsignedShort();
        }

        public function readUTF():String {
            return this.dataOrThrow().readUTF();
        }

        public function readUTFBytes(length:uint):String {
            return this.dataOrThrow().readUTFBytes(length);
        }
    }
}

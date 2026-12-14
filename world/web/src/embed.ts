import './layers/styles';
import { bootWorldApp } from './app';
import { EmbeddedTransport } from './transport';

bootWorldApp(new EmbeddedTransport());

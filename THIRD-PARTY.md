# Componentes de terceros · Third-party components

QR Creator se distribuye bajo la licencia MIT (archivo `LICENSE`). Usa estos componentes
de código abierto, cada uno con su propia licencia:

| Componente | Para qué | Licencia |
|---|---|---|
| egui / eframe / epaint | Interfaz gráfica | MIT o Apache-2.0 |
| winit | Ventanas en cada sistema | Apache-2.0 |
| qrcodegen (Project Nayuki) | Codificación QR | MIT |
| rqrr | Comprobar que el QR se lee | MIT o Apache-2.0 |
| image | Leer y guardar imágenes | MIT o Apache-2.0 |
| ab_glyph | Dibujar el texto del marco | Apache-2.0 |
| serde / serde_json | Guardar ajustes y diseños | MIT o Apache-2.0 |
| rfd | Cuadros de abrir y guardar (escritorio) | MIT |
| arboard | Portapapeles (escritorio) | MIT o Apache-2.0 |
| sys-locale | Idioma del sistema | MIT o Apache-2.0 |
| Inter (Rasmus Andersson) | Letra de la interfaz y del marco del QR | SIL OFL 1.1 (`assets/fonts/Inter-LICENSE.txt`) |
| Fuentes Ubuntu, Hack y Noto Emoji (incluidas en egui) | Símbolos e iconos | Ubuntu Font Licence, MIT, OFL-1.1 |

La lista completa de dependencias y sus versiones está en `Cargo.lock`.

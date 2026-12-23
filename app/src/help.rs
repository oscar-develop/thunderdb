//! The help: what each part of ThunderDB does, by topics that open one by one, with a search.
//! It is a section of the settings page.
//!
//! The text of a topic is written in lines: `- ` starts a list item and `` `code` `` is drawn
//! as code.

use eframe::egui::text::LayoutJob;
use eframe::egui::{
    CursorIcon, Label, Rect, RichText, Role, Sense, TextFormat, Ui, WidgetInfo, vec2,
};
use thunderdb_core::Text;
use thunderdb_core::search::fold;

use crate::i18n::{self, tr};
use crate::theme::{self, palette};
use crate::widgets::controls;
use crate::widgets::icons;

struct Topic {
    title: Text,
    body: Text,
}

const fn topic(title: Text, body: Text) -> Topic {
    Topic { title, body }
}

const TOPICS: &[Topic] = &[
    topic(
        Text::new("Para empezar", "Per començar", "Getting started"),
        Text::new(
            "ThunderDB se conecta a PostgreSQL, a Redis (o Valkey) y a MongoDB. Cada conexión se abre en su pestaña y puedes tener varias a la vez.\n\
             - Crea una conexión, prueba que funciona y ábrela con doble clic.\n\
             - La contraseña se guarda en el almacén de credenciales del sistema, nunca en un archivo.\n\
             - A la izquierda está lo que hay en la base de datos; a la derecha, los datos y las consultas.",
            "ThunderDB es connecta a PostgreSQL, a Redis (o Valkey) i a MongoDB. Cada connexió s'obre a la seva pestanya i en pots tenir diverses alhora.\n\
             - Crea una connexió, prova que funciona i obre-la amb doble clic.\n\
             - La contrasenya es desa al magatzem de credencials del sistema, mai en un fitxer.\n\
             - A l'esquerra hi ha el que conté la base de dades; a la dreta, les dades i les consultes.",
            "ThunderDB connects to PostgreSQL, Redis (or Valkey) and MongoDB. Each connection opens in its own tab and you can have several at once.\n\
             - Create a connection, test that it works and open it with a double click.\n\
             - The password is kept in the system's credential store, never in a file.\n\
             - On the left is what the database has; on the right, the data and the queries.",
        ),
    ),
    topic(
        Text::new(
            "Organizar las conexiones",
            "Organitzar les connexions",
            "Organising the connections",
        ),
        Text::new(
            "- Marca como favoritas las que más usas y saldrán arriba.\n\
             - Crea carpetas, arrastra las conexiones a ellas y pliégalas una a una o todas. Las carpetas también se arrastran, para ponerlas en el orden que quieras; el clic derecho hace lo mismo.\n\
             - Elige varias con su casilla, Ctrl+Clic o Mayús+Clic para abrirlas, moverlas o borrarlas juntas.\n\
             - El buscador no distingue mayúsculas ni tildes.",
            "- Marca com a favorites les que més fas servir i sortiran a dalt.\n\
             - Crea carpetes, arrossega-hi les connexions i plega-les una a una o totes. Les carpetes també s'arrosseguen, per posar-les en l'ordre que vulguis; el clic dret fa el mateix.\n\
             - Tria'n diverses amb la casella, Ctrl+Clic o Maj+Clic per obrir-les, moure-les o esborrar-les juntes.\n\
             - El cercador no distingeix majúscules ni accents.",
            "- Mark the ones you use most as favorites and they go to the top.\n\
             - Create folders, drag the connections to them and fold them one by one or all. Folders are dragged too, to put them in the order you like; a right click does the same.\n\
             - Choose several with their box, Ctrl+Click or Shift+Click to open, move or delete them together.\n\
             - The search ignores capitals and accents.",
        ),
    ),
    topic(
        Text::new(
            "Solo lectura y otras protecciones",
            "Només lectura i altres proteccions",
            "Read-only and other protections",
        ),
        Text::new(
            "Marca una conexión como de solo lectura (la de producción, por ejemplo) y no podrás cambiar nada: desaparecen los botones y además se rechaza cualquier comando que no sea de lectura.\n\
             - Lo peligroso pregunta antes: `DROP`, `TRUNCATE`, un `UPDATE` o `DELETE` sin `WHERE`, `FLUSHALL`…\n\
             - Si otra persona cambió el dato mientras lo editabas, no se guarda y se te avisa.\n\
             - TLS cifra la conexión; en PostgreSQL hay cuatro modos, del que no comprueba nada al que verifica el servidor.",
            "Marca una connexió com de només lectura (la de producció, per exemple) i no podràs canviar res: desapareixen els botons i a més es rebutja qualsevol ordre que no sigui de lectura.\n\
             - El que és perillós pregunta abans: `DROP`, `TRUNCATE`, un `UPDATE` o `DELETE` sense `WHERE`, `FLUSHALL`…\n\
             - Si una altra persona va canviar la dada mentre l'editaves, no es desa i se t'avisa.\n\
             - TLS xifra la connexió; a PostgreSQL hi ha quatre modes, del que no comprova res al que verifica el servidor.",
            "Mark a connection as read-only (the production one, say) and you can't change anything: the buttons go away and any command that isn't for reading is refused too.\n\
             - Dangerous things ask first: `DROP`, `TRUNCATE`, an `UPDATE` or `DELETE` without `WHERE`, `FLUSHALL`…\n\
             - If someone else changed the value while you were editing it, it isn't saved and you are told.\n\
             - TLS encrypts the connection; PostgreSQL has four modes, from checking nothing to verifying the server.",
        ),
    ),
    topic(
        Text::new(
            "Filtrar sin escribir consultas",
            "Filtrar sense escriure consultes",
            "Filtering without writing queries",
        ),
        Text::new(
            "Las tablas de PostgreSQL y las colecciones de MongoDB se filtran eligiendo campo, operador y valor. Puedes juntar varias condiciones, todas o cualquiera de ellas.\n\
             - Los operadores dependen del tipo: texto, número, fecha, sí o no, vacío, lista.\n\
             - El texto se busca tal como lo escribes: `%`, `_` o `*` no son comodines.\n\
             - El clic derecho en una celda filtra por su valor o lo excluye.\n\
             - `Escribir SQL` (o la consulta, o el patrón) enseña lo que se va a ejecutar para que lo cambies a mano.\n\
             - El último filtro de cada tabla se recuerda.",
            "Les taules de PostgreSQL i les col·leccions de MongoDB es filtren triant camp, operador i valor. Pots ajuntar diverses condicions, totes o qualsevol d'elles.\n\
             - Els operadors depenen del tipus: text, número, data, sí o no, buit, llista.\n\
             - El text se cerca tal com l'escrius: `%`, `_` o `*` no són comodins.\n\
             - El clic dret en una cel·la filtra pel seu valor o l'exclou.\n\
             - `Escriu SQL` (o la consulta, o el patró) ensenya el que s'executarà perquè ho canviïs a mà.\n\
             - L'últim filtre de cada taula es recorda.",
            "PostgreSQL tables and MongoDB collections are filtered by choosing a field, an operator and a value. You can join several conditions, all or any of them.\n\
             - The operators depend on the type: text, number, date, yes or no, empty, list.\n\
             - Text is searched as you type it: `%`, `_` or `*` are not wildcards.\n\
             - A right click on a cell filters by its value or excludes it.\n\
             - `Write SQL` (or query, or pattern) shows what is going to run so you can change it by hand.\n\
             - The last filter of each table is remembered.",
        ),
    ),
    topic(
        Text::new(
            "PostgreSQL: explorador y datos",
            "PostgreSQL: explorador i dades",
            "PostgreSQL: explorer and data",
        ),
        Text::new(
            "El explorador tiene esquemas, tablas, vistas, funciones, secuencias y tipos, y dentro de cada tabla sus columnas, índices, claves y disparadores.\n\
             - Doble clic en una tabla abre sus datos; el clic derecho enseña su DDL o copia su nombre.\n\
             - Pulsa una cabecera para ordenar; desde ella también se ocultan columnas.\n\
             - Si la tabla tiene clave primaria, puedes editar las celdas, añadir filas y borrarlas.\n\
             - `Exportar` escribe CSV, JSON o sentencias `INSERT` sin cargarlo todo en memoria.",
            "L'explorador té esquemes, taules, vistes, funcions, seqüències i tipus, i dins de cada taula les columnes, índexs, claus i disparadors.\n\
             - Doble clic en una taula n'obre les dades; el clic dret n'ensenya el DDL o en copia el nom.\n\
             - Prem una capçalera per ordenar; des d'allà també s'amaguen columnes.\n\
             - Si la taula té clau primària, pots editar les cel·les, afegir files i esborrar-les.\n\
             - `Exporta` escriu CSV, JSON o sentències `INSERT` sense carregar-ho tot a la memòria.",
            "The explorer has schemas, tables, views, functions, sequences and types, and inside each table its columns, indexes, keys and triggers.\n\
             - A double click on a table opens its data; the right click shows its DDL or copies its name.\n\
             - Click a header to sort; columns are hidden from there too.\n\
             - If the table has a primary key you can edit cells, add rows and delete them.\n\
             - `Export` writes CSV, JSON or `INSERT` statements without loading everything in memory.",
        ),
    ),
    topic(
        Text::new(
            "PostgreSQL: consultas SQL",
            "PostgreSQL: consultes SQL",
            "PostgreSQL: SQL queries",
        ),
        Text::new(
            "- Ctrl+Enter ejecuta la sentencia donde está el cursor, o lo que tengas elegido; Ctrl+Mayús+Enter, todo.\n\
             - Ctrl+Espacio sugiere tablas, columnas y funciones; Ctrl+Mayús+F da formato.\n\
             - Los resultados grandes llegan de 1.000 en 1.000 filas; `Seguir cargando` sigue donde estaba.\n\
             - Con el autocommit apagado, nada queda guardado hasta que pulses `Confirmar` (commit); `Deshacer` (rollback) lo descarta.\n\
             - El historial guarda tus consultas y puedes fijar las que más usas.",
            "- Ctrl+Enter executa la sentència on hi ha el cursor, o el que tinguis triat; Ctrl+Maj+Enter, tot.\n\
             - Ctrl+Espai suggereix taules, columnes i funcions; Ctrl+Maj+F dona format.\n\
             - Els resultats grans arriben de 1.000 en 1.000 files; `Continua carregant` segueix on era.\n\
             - Amb l'autocommit apagat, res queda desat fins que premis `Confirma` (commit); `Desfés` (rollback) ho descarta.\n\
             - L'historial desa les teves consultes i pots fixar les que més fas servir.",
            "- Ctrl+Enter runs the statement under the cursor, or what you have selected; Ctrl+Shift+Enter, everything.\n\
             - Ctrl+Space suggests tables, columns and functions; Ctrl+Shift+F formats.\n\
             - Large results come 1,000 rows at a time; `Load more` goes on from there.\n\
             - With autocommit off nothing is kept until you press `Commit`; `Roll back` discards it.\n\
             - The history keeps your queries and you can pin the ones you use most.",
        ),
    ),
    topic(
        Text::new(
            "PostgreSQL: por qué va lenta una consulta",
            "PostgreSQL: per què va lenta una consulta",
            "PostgreSQL: why a query is slow",
        ),
        Text::new(
            "Ctrl+E enseña el plan: los pasos que da PostgreSQL para responder, en forma de árbol, con el más lento resaltado.\n\
             - `EXPLAIN` solo lo calcula; `EXPLAIN ANALYZE` ejecuta la consulta de verdad y mide los tiempos.\n\
             - Un `Seq Scan` en una tabla grande con un filtro que deja pocas filas suele pedir un índice.\n\
             - Si las filas esperadas y las reales se parecen poco, prueba `ANALYZE` en la tabla.",
            "Ctrl+E ensenya el pla: els passos que fa PostgreSQL per respondre, en forma d'arbre, amb el més lent ressaltat.\n\
             - `EXPLAIN` només el calcula; `EXPLAIN ANALYZE` executa la consulta de debò i en mesura els temps.\n\
             - Un `Seq Scan` en una taula gran amb un filtre que deixa poques files sol demanar un índex.\n\
             - Si les files esperades i les reals s'assemblen poc, prova `ANALYZE` a la taula.",
            "Ctrl+E shows the plan: the steps PostgreSQL takes to answer, as a tree, with the slowest one highlighted.\n\
             - `EXPLAIN` only works it out; `EXPLAIN ANALYZE` really runs the query and measures the times.\n\
             - A `Seq Scan` on a large table with a filter that leaves few rows usually calls for an index.\n\
             - If the expected rows and the real ones are far apart, try `ANALYZE` on the table.",
        ),
    ),
    topic(
        Text::new("Redis: claves", "Redis: claus", "Redis: keys"),
        Text::new(
            "Las claves se ven en lista o en árbol, agrupadas por su prefijo (`usuarios:es:1`).\n\
             - Busca por nombre, tipo o si caducan: la búsqueda la hace el servidor sin bloquearlo. El filtro rápido solo mira las ya cargadas.\n\
             - Al abrir una clave ves su valor según el tipo (texto, hash, lista, set, sorted set o stream), con el JSON ordenado.\n\
             - Puedes cambiar el valor, el nombre y la caducidad. Ctrl+S guarda.\n\
             - Borrar una rama del árbol borra todas sus claves, y pregunta antes.",
            "Les claus es veuen en llista o en arbre, agrupades pel prefix (`usuaris:es:1`).\n\
             - Cerca per nom, tipus o si caduquen: la cerca la fa el servidor sense bloquejar-lo. El filtre ràpid només mira les ja carregades.\n\
             - En obrir una clau en veus el valor segons el tipus (text, hash, llista, set, sorted set o stream), amb el JSON ordenat.\n\
             - Pots canviar el valor, el nom i la caducitat. Ctrl+S desa.\n\
             - Esborrar una branca de l'arbre n'esborra totes les claus, i pregunta abans.",
            "Keys are shown as a list or as a tree, grouped by their prefix (`users:es:1`).\n\
             - Search by name, type or whether they expire: the server does it without being blocked. The quick filter only looks at the ones loaded.\n\
             - Opening a key shows its value by type (string, hash, list, set, sorted set or stream), with formatted JSON.\n\
             - You can change the value, the name and the expiry. Ctrl+S saves.\n\
             - Deleting a branch of the tree deletes all its keys, and asks first.",
        ),
    ),
    topic(
        Text::new(
            "Redis: consola, memoria y Pub/Sub",
            "Redis: consola, memòria i Pub/Sub",
            "Redis: console, memory and Pub/Sub",
        ),
        Text::new(
            "- La consola completa los comandos mientras escribes y enseña su sintaxis.\n\
             - Servidor muestra lo que cuenta `INFO`: versión, memoria, clientes…\n\
             - El análisis de memoria recorre toda la base en segundo plano y dice qué claves y prefijos ocupan más.\n\
             - El slow log enseña los comandos que han tardado.\n\
             - Pub/Sub escucha canales, también por patrón, y publica mensajes.",
            "- La consola completa les ordres mentre escrius i n'ensenya la sintaxi.\n\
             - Servidor mostra el que explica `INFO`: versió, memòria, clients…\n\
             - L'anàlisi de memòria recorre tota la base en segon pla i diu quines claus i prefixos ocupen més.\n\
             - El slow log ensenya les ordres que han trigat.\n\
             - Pub/Sub escolta canals, també per patró, i publica missatges.",
            "- The console completes commands as you type and shows their syntax.\n\
             - Server shows what `INFO` says: version, memory, clients…\n\
             - The memory analysis goes through the whole database in the background and says which keys and prefixes take the most.\n\
             - The slow log shows the commands that took long.\n\
             - Pub/Sub listens to channels, by pattern too, and publishes messages.",
        ),
    ),
    topic(
        Text::new(
            "MongoDB: documentos",
            "MongoDB: documents",
            "MongoDB: documents",
        ),
        Text::new(
            "- Busca con el filtro visual o escribiendo la consulta en JSON, con sugerencias de campos y operadores.\n\
             - También puedes poner proyección, orden, límite, índice que usar y tiempo máximo.\n\
             - Los documentos se ven en tabla, en JSON o en árbol; cada uno se puede editar, copiar, clonar o borrar.\n\
             - Al guardar se sustituye el documento solo si nadie lo ha cambiado desde que lo leíste.",
            "- Cerca amb el filtre visual o escrivint la consulta en JSON, amb suggeriments de camps i operadors.\n\
             - També pots posar projecció, ordre, límit, índex que cal fer servir i temps màxim.\n\
             - Els documents es veuen en taula, en JSON o en arbre; cadascun es pot editar, copiar, clonar o esborrar.\n\
             - En desar se substitueix el document només si ningú l'ha canviat des que el vas llegir.",
            "- Search with the visual filter or by writing the query in JSON, with suggestions of fields and operators.\n\
             - You can also set a projection, sort, limit, the index to use and a time limit.\n\
             - Documents are shown as a table, as JSON or as a tree; each can be edited, copied, cloned or deleted.\n\
             - Saving replaces the document only if nobody has changed it since you read it.",
        ),
    ),
    topic(
        Text::new(
            "MongoDB: agregación, esquema e índices",
            "MongoDB: agregació, esquema i índexs",
            "MongoDB: aggregation, schema and indexes",
        ),
        Text::new(
            "- Agregación: cada etapa transforma lo que sale de la anterior; añádelas desde el menú y guarda las que uses a menudo.\n\
             - Esquema: mira una muestra y dice qué campos hay y de qué tipos.\n\
             - Índices: su tamaño y cuánto se usan; se crean y se borran desde ahí.\n\
             - Validación: reglas que deben cumplir los documentos; puede proponerlas a partir de la muestra.\n\
             - La consola ejecuta cualquier comando con `runCommand`.",
            "- Agregació: cada etapa transforma el que surt de l'anterior; afegeix-les des del menú i desa les que facis servir sovint.\n\
             - Esquema: mira una mostra i diu quins camps hi ha i de quins tipus.\n\
             - Índexs: la mida i quant es fan servir; es creen i s'esborren des d'allà.\n\
             - Validació: regles que han de complir els documents; les pot proposar a partir de la mostra.\n\
             - La consola executa qualsevol ordre amb `runCommand`.",
            "- Aggregation: each stage transforms what comes out of the one before; add them from the menu and save the ones you use often.\n\
             - Schema: looks at a sample and says which fields there are and of which types.\n\
             - Indexes: their size and how much they are used; they are created and dropped there.\n\
             - Validation: rules documents must meet; it can propose them from the sample.\n\
             - The console runs any command with `runCommand`.",
        ),
    ),
    topic(
        Text::new("Si no conecta", "Si no connecta", "If it doesn't connect"),
        Text::new(
            "- Rechazada: el servidor no está en marcha, el puerto no es ese o un cortafuegos lo impide.\n\
             - Sin respuesta: suele faltar la VPN o que el servidor acepte tu dirección.\n\
             - Contraseña incorrecta: revisa también el usuario y, en MongoDB, la base donde se autentica.\n\
             - Error de TLS: comprueba si el servidor lo exige y si su certificado es de una autoridad conocida.\n\
             - F1 enseña los atajos de teclado.",
            "- Rebutjada: el servidor no està en marxa, el port no és aquest o un tallafoc ho impedeix.\n\
             - Sense resposta: sol faltar la VPN o que el servidor accepti la teva adreça.\n\
             - Contrasenya incorrecta: revisa també l'usuari i, a MongoDB, la base on s'autentica.\n\
             - Error de TLS: comprova si el servidor l'exigeix i si el seu certificat és d'una autoritat coneguda.\n\
             - F1 ensenya les dreceres de teclat.",
            "- Refused: the server isn't running, the port is another one or a firewall blocks it.\n\
             - No answer: usually the VPN is missing or the server doesn't accept your address.\n\
             - Wrong password: check the user too and, in MongoDB, the database it authenticates in.\n\
             - TLS error: check whether the server requires it and whether its certificate is from a known authority.\n\
             - F1 shows the keyboard shortcuts.",
        ),
    ),
];

/// With this many results or fewer, a search shows them already open.
const OPEN_RESULTS: usize = 3;

#[derive(Default)]
pub struct Help {
    query: String,
    /// The topic open.
    open: Option<usize>,
}

impl Help {
    pub fn ui(&mut self, ui: &mut Ui) {
        let p = palette(ui);
        ui.label(RichText::new(tr(i18n::HELP_INTRO)).color(p.muted));
        ui.add_space(8.0);
        let width = ui.available_width();
        controls::search_field(ui, &mut self.query, tr(i18n::HELP_SEARCH), width);
        ui.add_space(8.0);
        let found = matching(&self.query);
        if found.is_empty() {
            ui.label(RichText::new(tr(i18n::NO_MATCHES)).color(p.muted));
        }
        let searched = !self.query.trim().is_empty() && found.len() <= OPEN_RESULTS;
        for i in found {
            let topic = &TOPICS[i];
            let open = searched || self.open == Some(i);
            controls::card(ui, |ui| {
                ui.set_width(ui.available_width());
                let color = if open { p.accent_ink } else { p.ink };
                let size = vec2(ui.available_width(), 22.0);
                let (rect, row) = ui.allocate_exact_size(size, Sense::click());
                row.widget_info(|| WidgetInfo::labeled(Role::Button, true, tr(topic.title)));
                let galley = ui.painter().layout_no_wrap(
                    tr(topic.title).to_owned(),
                    theme::semibold(14.0),
                    color,
                );
                let at = rect.left_center() - vec2(0.0, galley.size().y / 2.0);
                ui.painter().galley(at, galley, color);
                let icon = if open {
                    &icons::CHEVRON_DOWN
                } else {
                    &icons::CHEVRON_RIGHT
                };
                let place =
                    Rect::from_center_size(rect.right_center() - vec2(8.0, 0.0), vec2(16.0, 16.0));
                icons::paint(ui.painter(), place, icon, p.muted);
                if row.on_hover_cursor(CursorIcon::PointingHand).clicked() {
                    self.open = (!open).then_some(i);
                }
                if open {
                    ui.add_space(4.0);
                    body(ui, tr(topic.body));
                }
            });
            ui.add_space(6.0);
        }
    }
}

/// The topics with every word of `query`, in the language of the window.
fn matching(query: &str) -> Vec<usize> {
    let query = fold(query);
    TOPICS
        .iter()
        .enumerate()
        .filter(|(_, t)| {
            let text = fold(&format!("{} {}", tr(t.title), tr(t.body)));
            query.split_whitespace().all(|w| text.contains(w))
        })
        .map(|(i, _)| i)
        .collect()
}

fn body(ui: &mut Ui, text: &str) {
    ui.spacing_mut().item_spacing.y = 5.0;
    for line in text.split('\n') {
        match line.strip_prefix("- ") {
            Some(item) => {
                ui.horizontal_top(|ui| {
                    ui.label(RichText::new("•").color(palette(ui).muted));
                    paragraph(ui, item);
                });
            }
            None => paragraph(ui, line),
        }
    }
}

fn paragraph(ui: &mut Ui, line: &str) {
    let p = palette(ui);
    let mut job = LayoutJob::default();
    job.wrap.max_width = ui.available_width();
    for (i, piece) in line.split('`').enumerate() {
        let format = if i % 2 == 1 {
            TextFormat {
                background: p.hover,
                ..TextFormat::simple(theme::mono(), p.ink)
            }
        } else {
            TextFormat::simple(theme::body(), p.ink)
        };
        job.append(piece, 0.0, format);
    }
    ui.add(Label::new(job).wrap());
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn topics_are_whole_in_the_three_languages() {
        for t in TOPICS {
            for (title, body) in [
                (t.title.es, t.body.es),
                (t.title.ca, t.body.ca),
                (t.title.en, t.body.en),
            ] {
                assert!(!title.is_empty() && !body.is_empty());
                assert_eq!(body.matches('`').count() % 2, 0, "{title}");
            }
            let items = |s: &str| s.matches("- ").count();
            assert_eq!(items(t.body.es), items(t.body.ca), "{}", t.title.es);
            assert_eq!(items(t.body.es), items(t.body.en), "{}", t.title.es);
        }
    }

    #[test]
    fn the_search_ignores_case_and_accents() {
        assert_eq!(matching("").len(), TOPICS.len());
        let first = tr(TOPICS[0].title).to_uppercase();
        assert!(matching(&first).contains(&0));
        assert!(matching("zzzz").is_empty());
    }
}

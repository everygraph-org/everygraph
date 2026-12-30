// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The separator of a table that no one says: tables as banks, spreadsheets, networks and
//! programs write them, each with the edges that a person reads in it.

use everygraph_core::{Memory, MemorySource};
use everygraph_ingest::text::{Question, TextError, TextOptions, TextReader};

use crate::text::{assert_same_everywhere, read};

/// What a table is read as when nobody says its separator.
enum Is {
    /// These edges, `source>target` with ` ; ` between two.
    Edges(&'static str),
    /// Refused, with each of these separators: those by which it is a table, below a title or not.
    Refused(&'static [&'static str]),
    /// Refused, since brackets are around what separates its columns.
    InBrackets,
    /// Another graph than these edges, and nothing says so: a fault that is known.
    Wrong(&'static str),
}
use Is::{Edges, InBrackets, Refused, Wrong};

/// The options that ask for the columns, each with its value; `invalid` is the number of lines
/// that are no valid row.
type Asked = &'static [(&'static str, &'static str)];

/// A list of neighbours in one field is one node, and the layout says so.
#[test]
fn a_list_of_neighbours_is_said_to_be_one_node() {
    let node = |id: &str| Some(format!("{id} is one node, and no list of nodes"));
    for (text, note) in [
        ("0\t1,2,3\n1\t2,3\n2\t0\n", node("1,2,3")),
        ("0\t1\n1\t2,3\n2\t10,20,300\n", node("10,20,300")),
        ("0\t1 2 3\n1\t2\n", node("1 2 3")),
        ("0\t[1, 2]\n1\t[]\n2\t[0]\n", node("[1, 2]")),
        ("0\t1;2;3\n1\t2;3\n", node("1;2;3")),
        // Numbers, and names with commas.
        ("0\t1,5\n1\t2,5\n", None),
        ("0\t1,234,567\n1\t2\n", None),
        ("0\t1,2,3\n1\tMilano, Roma\n", None),
        ("0,1\n1,2\n", None),
    ] {
        let (layout, ..) = read(text.as_bytes(), &TextOptions::default());
        assert_eq!(layout.ids_said(), note, "{text}");
    }
}

/// Each table is read as its edges, or is refused with every separator that it may have, the
/// right one among them. A form that is read wrongly is in the list too, so that it is seen.
#[test]
#[allow(clippy::too_many_lines, reason = "a list of tables")]
fn a_table_is_read_by_its_separator_or_refused_with_each_that_it_may_have() {
    #[rustfmt::skip]
    let tables: &[(&str, &str, Asked, Is)] = &[
        (
            "IT bank ; amount, one note with comma",
            "Mittente;Destinatario;Importo;Causale\n\
            anna;bruno;1,50;Affitto, gennaio\n\
            bruno;carla;200,00;saldo\n\
            carla;dan;1.234,56;cena\n",
            &[],
            Edges("anna>bruno ; bruno>carla ; carla>dan"),
        ),
        (
            "IT bank ; amount, every note with comma",
            "Mittente;Destinatario;Importo;Causale\n\
            anna;bruno;1,50;Affitto, gennaio\n\
            bruno;carla;200,00;saldo, fattura 12\n\
            carla;dan;1.234,56;cena, amici\n",
            &[],
            Edges("anna>bruno ; bruno>carla ; carla>dan"),
        ),
        (
            "IT bank ; amount, no note comma",
            "Mittente;Destinatario;Importo;Causale\n\
            anna;bruno;1,50;a\n\
            bruno;carla;200,00;b\n\
            carla;dan;1.234,56;c\n",
            &[],
            Edges("anna>bruno ; bruno>carla ; carla>dan"),
        ),
        (
            "DE bank ; amount with currency",
            "Auftraggeber;Empfänger;Betrag;Zweck\n\
            anna;bruno;1,50 €;Miete\n\
            bruno;carla;200,00 €;x\n\
            carla;dan;-3,10 €;y\n",
            &[],
            Edges("anna>bruno ; bruno>carla ; carla>dan"),
        ),
        (
            "FR ; amount, name with comma once",
            "Payeur;Bénéficiaire;Montant\n\
            anna;bruno;1,50\n\
            bruno;Dupont, SA;2,00\n\
            Dupont, SA;anna;3,00\n",
            &[],
            Edges("anna>bruno ; bruno>Dupont, SA ; Dupont, SA>anna"),
        ),
        (
            "; int amounts, notes with comma in all",
            "Mittente;Destinatario;Causale\n\
            anna;bruno;Affitto, gennaio\n\
            bruno;carla;saldo, fattura 12\n\
            carla;dan;cena, amici\n",
            &[],
            Edges("anna>bruno ; bruno>carla ; carla>dan"),
        ),
        (
            "; notes with comma in all, no header",
            "anna;bruno;Affitto, gennaio\n\
            bruno;carla;saldo, fattura 12\n\
            carla;dan;cena, amici\n",
            &[],
            Refused(&[",", ";"]),
        ),
        (
            "; percent",
            "Socio;Azienda;Quota\n\
            anna;bruno;12,5%\n\
            bruno;carla;50,0%\n\
            carla;dan;3,2%\n",
            &[],
            Edges("anna>bruno ; bruno>carla ; carla>dan"),
        ),
        (
            "; date, time",
            "Da;A;Quando\n\
            anna;bruno;28/12/2026, 10:30\n\
            bruno;carla;29/12/2026, 11:00\n\
            carla;dan;30/12/2026, 11:00\n",
            &[],
            Edges("anna>bruno ; bruno>carla ; carla>dan"),
        ),
        (
            "; two amounts",
            "Socio;Azienda;Quota;Valore\n\
            anna;bruno;12,5;1,50\n\
            bruno;carla;50;200,00\n\
            carla;dan;3,2;1.234,56\n",
            &[],
            Edges("anna>bruno ; bruno>carla ; carla>dan"),
        ),
        (
            "; amount quoted note",
            "Socio;Azienda;Quota;Nota\n\
            anna;bruno;1,50;\"a, b\"\n\
            bruno;carla;200,00;\"c\"\n\
            carla;dan;1.234,56;\"d, e; f\"\n",
            &[],
            Edges("anna>bruno ; bruno>carla ; carla>dan"),
        ),
        (
            ", tags ; in all",
            "user,friend,tags\n\
            anna,bruno,a;b\n\
            bruno,carla,c;d;e\n\
            carla,dan,x;y\n",
            &[],
            Edges("anna>bruno ; bruno>carla ; carla>dan"),
        ),
        (
            ", genres | in most",
            "user,friend,genres\n\
            anna,bruno,Action|Crime\n\
            bruno,carla,Drama\n\
            carla,dan,Comedy|Romance|War\n",
            &[],
            Edges("anna>bruno ; bruno>carla ; carla>dan"),
        ),
        (
            ", genres | , known names",
            "source,target,genres\n\
            anna,bruno,Action|Crime\n\
            bruno,carla,Drama\n\
            carla,dan,Comedy|Romance|War\n",
            &[],
            Edges("anna>bruno ; bruno>carla ; carla>dan"),
        ),
        (
            ", user agent",
            "user,friend,agent\n\
            anna,bruno,Mozilla/5.0 (X11; Linux)\n\
            bruno,carla,Mozilla/5.0 (Windows NT 10.0; Win64; x64)\n\
            carla,dan,curl/8\n",
            &[],
            Edges("anna>bruno ; bruno>carla ; carla>dan"),
        ),
        (
            ", html entities",
            "user,friend,text\n\
            anna,bruno,a &amp; b\n\
            bruno,carla,x &lt; y\n\
            carla,dan,fine\n",
            &[],
            Edges("anna>bruno ; bruno>carla ; carla>dan"),
        ),
        (
            ", name with blanks",
            "Full Name,Best Friend,Home Town\n\
            anna,bruno,New York\n\
            bruno,carla,Los Angeles\n\
            carla,dan,San Marino\n",
            &[],
            Edges("anna>bruno ; bruno>carla ; carla>dan"),
        ),
        (
            ", Gephi",
            "Source,Target,Type,Id,Label,Weight\n\
            anna,bruno,Directed,1,a;b,1\n\
            bruno,carla,Directed,2,c;d,2\n\
            carla,dan,Directed,3,e|f,3\n",
            &[],
            Edges("anna>bruno ; bruno>carla ; carla>dan"),
        ),
        (
            ", Excel US amounts quoted",
            "Payer,Payee,Amount\n\
            anna,bruno,\"1,500.00\"\n\
            bruno,carla,\"2,000.00\"\n\
            carla,dan,3.00\n",
            &[],
            Edges("anna>bruno ; bruno>carla ; carla>dan"),
        ),
        (
            ", timestamps",
            "who,whom,at\n\
            anna,bruno,2026-12-01 10:00:00\n\
            bruno,carla,2026-12-01 10:00:00\n\
            carla,dan,2026-12-01 10:00:00\n",
            &[],
            Edges("anna>bruno ; bruno>carla ; carla>dan"),
        ),
        (
            ", spaces after",
            "anna, bruno\n\
            bruno, carla\n\
            carla, dan\n",
            &[],
            Edges("anna>bruno ; bruno>carla ; carla>dan"),
        ),
        (
            ", tab after comma",
            "anna,\tbruno\n\
            bruno,\tcarla\n\
            carla,\tdan\n",
            &[],
            Edges("anna>bruno ; bruno>carla ; carla>dan"),
        ),
        (
            "; tab after",
            "anna;\tbruno\n\
            bruno;\tcarla\n\
            carla;\tdan\n",
            &[],
            Edges("anna>bruno ; bruno>carla ; carla>dan"),
        ),
        (
            "tab after comma, ints",
            "1,\t2\n\
            2,\t3\n\
            3,\t1\n",
            &[],
            Edges("1>2 ; 2>3 ; 3>1"),
        ),
        (
            "space after ;",
            "anna; bruno\n\
            bruno; carla\n\
            carla; dan\n",
            &[],
            Edges("anna>bruno ; bruno>carla ; carla>dan"),
        ),
        (
            "TSV names with comma",
            "Da\tA\tNota\n\
            anna\tbruno\tAffitto, gennaio\n\
            bruno\tcarla\tsaldo, fattura 12\n\
            carla\tdan\tcena, amici\n",
            &[],
            Edges("anna>bruno ; bruno>carla ; carla>dan"),
        ),
        (
            "TSV one short row, notes with comma",
            "Da\tA\tNota\n\
            anna\tbruno\tAffitto, gennaio\n\
            bruno\tcarla\tsaldo, fattura 12\n\
            carla\tdan\tcena, amici\n\
            dan\tanna\n",
            &[("invalid", "1")],
            Edges("anna>bruno ; bruno>carla ; carla>dan"),
        ),
        (
            "TSV decimal commas",
            "Da\tA\tImporto\n\
            anna\tbruno\t1,50\n\
            bruno\tcarla\t200,00\n\
            carla\tdan\t1.234,56\n",
            &[],
            Edges("anna>bruno ; bruno>carla ; carla>dan"),
        ),
        (
            "TSV decimal commas, note",
            "Da\tA\tImporto\tNota\n\
            anna\tbruno\t1,50\tAffitto, gennaio\n\
            bruno\tcarla\t200,00\tsaldo\n\
            carla\tdan\t1.234,56\tcena\n",
            &[],
            Edges("anna>bruno ; bruno>carla ; carla>dan"),
        ),
        (
            "TSV trailing short rows no comma",
            "a\tb\tn\n\
            anna\tbruno\tx\n\
            bruno\tcarla\n\
            carla\tdan\tz\n",
            &[("invalid", "1")],
            Edges("anna>bruno ; carla>dan"),
        ),
        (
            "SNAP",
            "# Directed graph: x.txt\n\
            # Nodes: 3, Edges: 3\n\
            # FromNodeId\tToNodeId\n\
            1\t2\n\
            2\t3\n\
            3\t1\n",
            &[],
            Edges("1>2 ; 2>3 ; 3>1"),
        ),
        (
            "SNAP blanks temporal",
            "1 2 1217567877\n\
            2 3 1217573801\n\
            3 1 1217606247\n",
            &[],
            Edges("1>2 ; 2>3 ; 3>1"),
        ),
        (
            "SNAP csv bitcoin",
            "6,2,4,1289241911.72836\n\
            6,5,2,1289241941.53378\n\
            1,15,1,1289243140.39049\n",
            &[],
            Edges("6>2 ; 6>5 ; 1>15"),
        ),
        (
            "SNAP reddit TSV",
            "SOURCE_SUBREDDIT\tTARGET_SUBREDDIT\tPOST_ID\tTIMESTAMP\tLINK_SENTIMENT\tPROPERTIES\n\
            leagueoflegends\tteamredditteams\t1u4nrps\t2013-12-31 16:39:58\t1\t345.0,298.0,0.75\n\
            b\tc\t1u4qkd\t2013-12-31 18:18:37\t-1\t101.0,98.0,0.7\n",
            &[],
            Edges("leagueoflegends>teamredditteams ; b>c"),
        ),
        (
            "Konect weighted tab after",
            "% sym weighted\n\
            1 2\t1 1082040961\n\
            2 3\t1 1082155839\n\
            3 1\t1 1082414391\n",
            &[],
            Edges("1>2 ; 2>3 ; 3>1"),
        ),
        (
            "networkx, no data",
            "1 2 {}\n\
            2 3 {}\n\
            3 1 {}\n",
            &[],
            Edges("1>2 ; 2>3 ; 3>1"),
        ),
        (
            "networkx, one attribute",
            "1 2 {'weight': 3}\n\
            2 3 {'weight': 4}\n\
            3 1 {'weight': 5}\n",
            &[],
            Edges("1>2 ; 2>3 ; 3>1"),
        ),
        (
            "networkx, two attributes",
            "1 2 {'weight': 3, 'year': 2020}\n\
            2 3 {'weight': 4, 'year': 2021}\n\
            3 1 {'weight': 5, 'year': 2022}\n",
            &[],
            Edges("1>2 ; 2>3 ; 3>1"),
        ),
        (
            "blanks, lat,lon",
            "anna bruno 45.1,9.2\n\
            bruno carla 45.2,9.3\n\
            carla dan 45.3,9.4\n",
            &[],
            Wrong("anna>bruno ; bruno>carla ; carla>dan"),
        ),
        (
            "blanks, list of tags",
            "anna bruno a,b\n\
            bruno carla c,d\n\
            carla dan e,f\n",
            &[],
            Wrong("anna>bruno ; bruno>carla ; carla>dan"),
        ),
        (
            "blanks, list of tags, uneven",
            "anna bruno a,b\n\
            bruno carla c\n\
            carla dan e,f,g\n",
            &[],
            Refused(&["space"]),
        ),
        (
            "blanks, header",
            "from to tags\n\
            anna bruno a,b\n\
            bruno carla c,d\n\
            carla dan e,f\n",
            &[],
            Edges("anna>bruno ; bruno>carla ; carla>dan"),
        ),
        (
            "blanks decimals",
            "anna bruno 1,50\n\
            bruno carla 2,75\n\
            carla dan 3,00\n",
            &[],
            Refused(&[",", "space"]),
        ),
        (
            "ncol LGL",
            "anna bruno 0.5\n\
            bruno carla 1.5\n\
            carla dan 2\n",
            &[],
            Edges("anna>bruno ; bruno>carla ; carla>dan"),
        ),
        (
            ", address then number",
            "Via Roma 12,Via Po 3\n\
            Via Po 3,Via Adda 7\n",
            &[],
            Edges("Via Roma 12>Via Po 3 ; Via Po 3>Via Adda 7"),
        ),
        (
            ", name with number, int target",
            "Via Roma 12,45\n\
            Via Po 3,12\n\
            Via Adda 7,45\n",
            &[],
            Refused(&[",", "space"]),
        ),
        (
            ", product code",
            "Item A 1,2\n\
            Item B 2,3\n\
            Item C 3,4\n",
            &[],
            Refused(&[",", "space"]),
        ),
        (
            "| table, notes with comma",
            "who|whom|note\n\
            anna|bruno|Affitto, gennaio\n\
            bruno|carla|saldo, fattura 12\n\
            carla|dan|cena, amici\n",
            &[],
            Edges("anna>bruno ; bruno>carla ; carla>dan"),
        ),
        (
            "| table sql",
            "\x20who | whom | n \n\
            anna | bruno | 1\n\
            bruno | carla | 2\n\
            carla | dan | 3\n",
            &[],
            Edges("anna>bruno ; bruno>carla ; carla>dan"),
        ),
        (
            "| table, times",
            "who|whom|amount\n\
            anna|bruno|1,50\n\
            bruno|carla|200,00\n\
            carla|dan|1.234,56\n",
            &[],
            Edges("anna>bruno ; bruno>carla ; carla>dan"),
        ),
        (
            "Facebook/LinkedIn",
            "First Name,Last Name,URL,Email Address,Company,Position,Connected On\n\
            anna,bruno,https://x,,\"Acme, Inc.\",CEO; CTO,28 Dec 2026\n\
            bruno,carla,https://y,,Foo,Dev,27 Dec 2026\n\
            carla,dan,https://z,,Bar,Ops,26 Dec 2026\n",
            &[],
            Edges("anna>bruno ; bruno>carla ; carla>dan"),
        ),
        (
            "title , over ; bank",
            "Movimenti, dicembre 2026;;;\n\
            Mittente;Destinatario;Importo;Causale\n\
            anna;bruno;1,50;a\n\
            bruno;carla;2,00;b, c\n\
            carla;dan;3,00;d\n",
            &[],
            Refused(&[";"]),
        ),
        (
            "title , over ; bank bare",
            "Movimenti, dicembre 2026\n\
            Mittente;Destinatario;Importo\n\
            anna;bruno;1,50\n\
            bruno;carla;2,00\n\
            carla;dan;3,00\n",
            &[],
            Refused(&[";"]),
        ),
        (
            "title , over ; names",
            "Soci, elenco\n\
            Socio;Amico\n\
            Rossi, Anna;Bianchi, B\n\
            Bianchi, B;Verdi, C\n",
            &[],
            Refused(&[";"]),
        ),
        (
            "title ; none, over ,",
            "Report December\n\
            user,friend,tags\n\
            anna,bruno,a;b\n\
            bruno,carla,c;d\n\
            carla,dan,e;f\n",
            &[],
            Refused(&[","]),
        ),
        (
            "total at the bottom ;",
            "Mittente;Destinatario;Importo\n\
            anna;bruno;1,50\n\
            bruno;carla;200,00\n\
            carla;dan;1.234,56\n\
            Totale;;1.436,06\n",
            &[("invalid", "1")],
            Edges("anna>bruno ; bruno>carla ; carla>dan"),
        ),
        (
            "asked ; amount, note",
            "Mittente;Destinatario;Importo;Causale\n\
            anna;bruno;1,50;Affitto, gennaio\n\
            bruno;carla;200,00;saldo\n\
            carla;dan;1.234,56;cena\n",
            &[("weight", "Importo")],
            Edges("anna>bruno ; bruno>carla ; carla>dan"),
        ),
        (
            "asked by name",
            "Mittente;Destinatario;Importo;Causale\n\
            anna;bruno;1,50;Affitto, gennaio\n\
            bruno;carla;200,00;saldo\n\
            carla;dan;1.234,56;cena\n",
            &[("source", "Mittente"), ("target", "Destinatario")],
            Edges("anna>bruno ; bruno>carla ; carla>dan"),
        ),
        (
            "asked source only",
            "Mittente;Destinatario;Importo;Causale\n\
            anna;bruno;1,50;Affitto, gennaio\n\
            bruno;carla;200,00;saldo\n\
            carla;dan;1.234,56;cena\n",
            &[("source", "Mittente")],
            Edges("anna>bruno ; bruno>carla ; carla>dan"),
        ),
        (
            "asked by position",
            "Mittente;Destinatario;Importo;Causale\n\
            anna;bruno;1,50;Affitto, gennaio\n\
            bruno;carla;200,00;saldo\n\
            carla;dan;1.234,56;cena\n",
            &[("source", "1"), ("target", "2")],
            Edges("anna>bruno ; bruno>carla ; carla>dan"),
        ),
        (
            "adjacency",
            "a,b,c\n\
            b,c\n\
            c,a,d\n",
            &[("invalid", "1")],
            Edges("a>b ; c>a"),
        ),
        (
            "ids 10,0 no pair",
            "id1;id2;peso\n\
            10,0;11,0;1,5\n\
            11,0;12,0;2,5\n",
            &[],
            Edges("10>11 ; 11>12"),
        ),
        (
            "ends decimals third asked",
            "quota;da;a\n\
            1,5;anna;bruno\n\
            2,5;bruno;carla\n",
            &[("source", "da"), ("target", "a")],
            Edges("anna>bruno ; bruno>carla"),
        ),
        (
            "decimals first",
            "Quota;Da;A\n\
            1,5;anna;bruno\n\
            2,5;bruno;carla\n",
            &[("source", "2"), ("target", "3")],
            Edges("anna>bruno ; bruno>carla"),
        ),
        (
            "lat;lon both ,",
            "Da;A;Pos\n\
            anna;bruno;45,1 9,2\n\
            bruno;carla;45,2 9,3\n\
            carla;dan;1,1 2,2\n",
            &[],
            Edges("anna>bruno ; bruno>carla ; carla>dan"),
        ),
        (
            "nx 3 attributes",
            "1 2 {'weight': 3, 'year': 2020, 'kind': 'a'}\n\
            2 3 {'weight': 4, 'year': 2021, 'kind': 'b'}\n\
            3 1 {'weight': 5, 'year': 2022, 'kind': 'c'}\n",
            &[],
            Edges("1>2 ; 2>3 ; 3>1"),
        ),
        (
            "nx uneven attributes",
            "1 2 {'weight': 3, 'year': 2020}\n\
            2 3 {'weight': 4}\n\
            3 1 {'weight': 5, 'year': 2022, 'k': 1}\n",
            &[],
            Edges("1>2 ; 2>3 ; 3>1"),
        ),
        (
            "nx names",
            "anna bruno {'weight': 3, 'year': 2020}\n\
            bruno carla {'weight': 4, 'year': 2021}\n",
            &[],
            Edges("anna>bruno ; bruno>carla"),
        ),
        (
            "nx .txt",
            "0 1 {'weight': 3, 'year': 2020}\n\
            1 2 {'weight': 4, 'year': 2021}\n",
            &[],
            Edges("0>1 ; 1>2"),
        ),
        (
            "nx .csv delimiter ,",
            "1,2,{'weight': 3, 'year': 2020}\n\
            2,3,{'weight': 4, 'year': 2021}\n",
            &[],
            Edges("1>2 ; 2>3"),
        ),
        (
            "nx tab",
            "1\t2\t{'weight': 3, 'year': 2020}\n\
            2\t3\t{'weight': 4, 'year': 2021}\n",
            &[],
            Edges("1>2 ; 2>3"),
        ),
        (
            "nx weighted",
            "1 2 0.5\n\
            2 3 1.5\n\
            3 1 2.0\n",
            &[],
            Edges("1>2 ; 2>3 ; 3>1"),
        ),
        (
            "nx adjlist",
            "#a.py\n\
            # GMT Tue\n\
            # \n\
            1 2 3\n\
            2 3\n\
            3 1\n",
            &[("invalid", "2")],
            Edges("1>2"),
        ),
        (
            "konect trailing blank",
            "% sym unweighted\n\
            1 2 \n\
            2 3 \n\
            3 1 \n",
            &[],
            Edges("1>2 ; 2>3 ; 3>1"),
        ),
        (
            "konect 4 blanks",
            "% asym positive\n\
            1 2 1 1082040961\n\
            2 3 1 1082155839\n",
            &[],
            Edges("1>2 ; 2>3"),
        ),
        (
            "phones",
            "333 1234567,347 7654321\n\
            347 7654321,333 1234569\n",
            &[],
            Edges("333 1234567>347 7654321 ; 347 7654321>333 1234569"),
        ),
        (
            "dates in ends ,",
            "2026-01-01 10:00,2026-01-02 11:00\n\
            2026-01-02 11:00,2026-01-03 11:00\n",
            &[],
            Edges("2026-01-01 10:00>2026-01-02 11:00 ; 2026-01-02 11:00>2026-01-03 11:00"),
        ),
        (
            "title same commas as rows, city",
            "Soci, elenco\n\
            Socio;Amico;Luogo\n\
            anna;bruno;Roma, Lazio\n\
            bruno;carla;Oslo, Norvegia\n\
            carla;dan;Bari, Puglia\n",
            &[],
            Refused(&[";"]),
        ),
        (
            "title same commas, amounts",
            "Soci, elenco\n\
            Socio;Amico;Euro\n\
            anna;bruno;1,50\n\
            bruno;carla;2,50\n\
            carla;dan;3,50\n",
            &[],
            Refused(&[";"]),
        ),
        (
            "asked IT weight+time",
            "Mittente;Destinatario;Importo;Data;Causale\n\
            anna;bruno;1,50;2026-12-28;a, b\n\
            bruno;carla;2,50;2026-12-29;c\n",
            &[("source", "Mittente"), ("target", "Destinatario"), ("weight", "Importo"), ("time", "Data")],
            Edges("anna>bruno ; bruno>carla"),
        ),
        (
            "NetworkX, names and a text with a comma",
            "anna bruno {'weight': 1.5, 'kind': 'a, b'}\n\
            bruno carla {'weight': 2.5, 'kind': 'c, d'}\n",
            &[],
            Edges("anna>bruno ; bruno>carla"),
        ),
        (
            "NetworkX, a text with ;",
            "anna bruno {'kind': 'a; b', 'year': 2020}\n\
            bruno carla {'kind': 'c; d', 'year': 2021}\n",
            &[],
            Edges("anna>bruno ; bruno>carla"),
        ),
        (
            "NetworkX, braces in braces",
            "1 2 {'at': {'x': 1, 'y': 2}, 'k': 1}\n\
            2 3 {'at': {}, 'k': 1}\n",
            &[],
            Edges("1>2 ; 2>3"),
        ),
        (
            "NetworkX, names with blanks",
            "New York {'w': 1, 'y': 2}\n\
            Los Angeles {'w': 2, 'y': 3}\n",
            &[],
            Edges("New>York ; Los>Angeles"),
        ),
        (
            "NetworkX, both names with blanks",
            "New York Los Angeles {'w': 1, 'y': 2}\n\
            Los Angeles San Marino {'w': 2, 'y': 3}\n",
            &[],
            Wrong("New York>Los Angeles ; Los Angeles>San Marino"),
        ),
        (
            "blanks, a place in brackets",
            "anna bruno (45.1, 9.2)\n\
            bruno carla (45.2, 9.3)\n",
            &[],
            Edges("anna>bruno ; bruno>carla"),
        ),
        (
            "; names with brackets",
            "Rossi (Anna, x);Bianchi (Bruno, y)\n\
            Bianchi (Bruno, y);Verdi (Carla, z)\n",
            &[],
            Edges("Rossi (Anna, x)>Bianchi (Bruno, y) ; Bianchi (Bruno, y)>Verdi (Carla, z)"),
        ),
        (
            ", names with a bracket that nothing closes",
            "anna (x,bruno\n\
            bruno,carla (y\n\
            carla (z,dan\n",
            &[],
            Edges("anna (x>bruno ; bruno>carla (y ; carla (z>dan"),
        ),
        (
            ", with a tab in each note",
            "Da,A,Nota\n\
            a,b,x\ty\n\
            b,c,z\tw\n",
            &[],
            Edges("a>b ; b>c"),
        ),
        (
            "blanks, integers and two tags",
            "1 2 a,b\n\
            2 3 c,d\n",
            &[],
            Edges("1>2 ; 2>3"),
        ),
        (
            "blanks, integers and a place",
            "1 2 45.1,9.2\n\
            2 3 45.2,9.3\n",
            &[],
            Edges("1>2 ; 2>3"),
        ),
        (
            "blanks, integers and tags with ;",
            "1 2 a;b\n\
            2 3 c;d\n",
            &[],
            Refused(&[";", "space"]),
        ),
        (
            "blanks, integers and tags of several lengths with ;",
            "1 2 a;b\n\
            2 3 c;d;e\n\
            3 4 f;g;h;i\n",
            &[],
            Refused(&["space"]),
        ),
        (
            "blanks, integers and decimals",
            "1 2 1,50\n\
            2 3 2,75\n",
            &[],
            Refused(&[",", "space"]),
        ),
        (
            "blanks, integers and lists of them",
            "1 2 3,4,5\n\
            2 3 4,5,6\n",
            &[],
            Refused(&[",", "space"]),
        ),
        (
            ", phone numbers in three groups",
            "333 123 4567,347 765 4321\n\
            347 765 4321,333 123 4569\n",
            &[],
            Refused(&[",", "space"]),
        ),
        (
            ", phone numbers in three groups, and a word",
            "333 123 4567,347 765 4321,call\n\
            347 765 4321,333 123 4569,text\n",
            &[],
            Refused(&[",", "space"]),
        ),
        (
            "; phone numbers in three groups",
            "333 123 4567;347 765 4321\n\
            347 765 4321;333 123 4569\n",
            &[],
            Refused(&[";", "space"]),
        ),
        (
            ", names that start with two integers",
            "12 5 Main St,45\n\
            3 7 High St,46\n",
            &[],
            Wrong("12 5 Main St>45 ; 3 7 High St>46"),
        ),
        (
            "a title, over rows by ; with no header",
            "Rete, dicembre\n\
            anna;bruno;1,50\n\
            bruno;carla;2,00\n\
            carla;dan;3,00\n",
            &[],
            Refused(&[",", ";"]),
        ),
        (
            "a title of three words, over a table with two commas in each row",
            "Rete, dicembre, 2026\n\
            Mittente;Destinatario;Importo;Causale\n\
            anna;bruno;1,50;a, b\n\
            bruno;carla;2,00;c, d\n\
            carla;dan;3,00;e, f\n",
            &[],
            Refused(&[";"]),
        ),
        (
            "the same, over rows with no header",
            "Rete, dicembre, 2026\n\
            anna;bruno;1,50;a, b\n\
            bruno;carla;2,00;c, d\n",
            &[],
            Wrong("anna>bruno ; bruno>carla"),
        ),
        (
            "KONECT, a comma in the times",
            "% asym weighted\n\
            1 2 1,5\n\
            2 3 2,5\n",
            &[],
            Edges("1>2 ; 2>3"),
        ),
        (
            "| lists of tags",
            "movie|friend|tags\n\
            a|b|x,y\n\
            b|c|z\n\
            c|d|u,v,w\n",
            &[],
            Edges("a>b ; b>c ; c>d"),
        ),
        (
            "Python, tuples of integers",
            "(1, 2)\n\
            (2, 3)\n\
            (3, 1)\n",
            &[],
            InBrackets,
        ),
        (
            "Python, tuples of texts",
            "('anna', 'bruno')\n\
            ('bruno', 'carla')\n",
            &[],
            InBrackets,
        ),
        (
            "Python, tuples with attributes",
            "(1, 2, {'weight': 3})\n\
            (2, 3, {'weight': 4})\n",
            &[],
            InBrackets,
        ),
        (
            "Python, a list of edges",
            "[(1, 2), (2, 3), (3, 1)]\n",
            &[],
            InBrackets,
        ),
        (
            "Python, a list in a tuple",
            "('it (a, b', [1, 2])\n\
            (\"it's\", [2, 3])\n",
            &[],
            InBrackets,
        ),
        (
            ", an object of two members, no header",
            "anna,bruno,{\"x\": 0, \"y\": 2}\n\
            bruno,carla,{\"x\": 1, \"y\": 3}\n",
            &[],
            InBrackets,
        ),
        (
            ", names with a comma in brackets",
            "Springfield (IL, USA),Boston (MA, USA)\n\
            Boston (MA, USA),Portland (OR, USA)\n",
            &[],
            InBrackets,
        ),
        (
            ", the same in quotes",
            "\"Springfield (IL, USA)\",\"Boston (MA, USA)\"\n\
            \"Boston (MA, USA)\",\"Portland (OR, USA)\"\n",
            &[],
            Edges("Springfield (IL, USA)>Boston (MA, USA) ; Boston (MA, USA)>Portland (OR, USA)"),
        ),
        (
            ", pairs with no blank",
            "(1,2)\n\
            (2,3)\n",
            &[],
            InBrackets,
        ),
        (
            "blanks, brackets in some notes",
            "anna bruno (a)\n\
            bruno carla (b c)\n\
            carla dan x\n",
            &[("invalid", "1")],
            Edges("anna>bruno ; carla>dan"),
        ),
        (
            "blanks, a text in quotes with a comma",
            "anna bruno \"hello, world\"\n\
            bruno carla \"good, bye\"\n",
            &[],
            Edges("anna>bruno ; bruno>carla"),
        ),
        (
            "blanks, a text in quotes with ;",
            "anna bruno \"hello; world\"\n\
            bruno carla \"good; bye\"\n",
            &[],
            Edges("anna>bruno ; bruno>carla"),
        ),
        (
            "blanks, a text in quotes that ends with a backslash",
            "anna bruno \"C:\\, D:\\\"\n\
            bruno carla \"E:\\, F:\\\"\n",
            &[],
            Edges("anna>bruno ; bruno>carla"),
        ),
        (
            "three columns, a tab after each comma",
            "1,\t2,\t5\n\
            2,\t3,\t6\n",
            &[],
            Edges("1>2 ; 2>3"),
        ),
        (
            "tab, every first name ends with a comma and has one in it",
            "Verdi, Inc.,\tElodie Bianchi\n\
            Rossi, Inc.,\tAnna Neri\n",
            &[],
            Refused(&["tab", ","]),
        ),
        (
            "tab, every first field is a list that ends with a comma",
            "1,2,\t3\n\
            4,5,\t6\n",
            &[],
            Refused(&["tab", ","]),
        ),
        (
            ", a part of a name in quotes with a comma",
            "Acme \"Foo, Bar\" Inc,Beta\n\
            Zed \"Foo, Bar\" Inc,Acme\n",
            &[],
            InBrackets,
        ),
        (
            "tab, a name that ends with a comma",
            "Rossi Inc.,\tVerdi\n\
            Verdi\tNeri\n",
            &[],
            Edges("Rossi Inc.,>Verdi ; Verdi>Neri"),
        ),
        (
            ", names that start with an apostrophe",
            "'Ndrina,'Ntoni\n\
            'Ntoni,'Nuccio\n",
            &[],
            Edges("'Ndrina>'Ntoni ; 'Ntoni>'Nuccio"),
        ),
        (
            "R, every text in quotes",
            "\"from\" \"to\" \"note\"\n\
            \"anna\" \"bruno\" \"hello, world\"\n\
            \"bruno\" \"carla\" \"good, bye\"\n",
            &[],
            Edges("anna>bruno ; bruno>carla"),
        ),
        (
            ", inches",
            "pipe 5\",pipe 6\"\n\
            pipe 6\",pipe 7\"\n",
            &[],
            Edges("pipe 5\">pipe 6\" ; pipe 6\">pipe 7\""),
        ),
        (
            ", a nickname in quotes",
            "Anna \"Ann\" Rossi,Bruno \"B\" Verdi\n\
            Bruno \"B\" Verdi,Carla Neri\n",
            &[],
            Edges("Anna \"Ann\" Rossi>Bruno \"B\" Verdi ; Bruno \"B\" Verdi>Carla Neri"),
        ),
        (
            "NetworkX, a brace in some texts",
            "1 2 {'note': 'a } b', 'year': 2020}\n\
            2 3 {'note': 'c', 'year': 2021}\n",
            &[],
            Edges("1>2 ; 2>3"),
        ),
        (
            "NetworkX, names and a brace in every text",
            "anna bruno {'note': 'a } b', 'year': 2020}\n\
            bruno carla {'note': 'it\\'s } {', 'year': 2021}\n\
            carla dan {'note': \"it's }\", 'year': 2022}\n",
            &[],
            Edges("anna>bruno ; bruno>carla ; carla>dan"),
        ),
        (
            "blanks, a word with an apostrophe in braces",
            "1 2 {it's, a}\n\
            2 3 {it's, b}\n",
            &[],
            Edges("1>2 ; 2>3"),
        ),
        (
            "a comma in the name of a column, a weight at the third",
            "IBAN payer;IBAN payee;amount, EUR\n\
            anna;bruno;1,50\n\
            bruno;carla;2,50\n",
            &[("weight", "3")],
            Edges("anna>bruno ; bruno>carla"),
        ),
        (
            "blanks or a comma, a weight at the third",
            "Via Roma 12,45\n\
            Via Po 3,12\n",
            &[("weight", "3")],
            Refused(&["space"]),
        ),
        (
            "a colon after the first node, blanks",
            "0: 1\n0: 2\n1: 2\n",
            &[],
            Refused(&[":", "space"]),
        ),
        (
            "a list of neighbours, blanks",
            "0: 1 2\n1: 2 0\n2: 0 1\n",
            &[],
            Refused(&[":", "space"]),
        ),
        (
            "a list of neighbours, commas",
            "0: 1, 2\n1: 2, 0\n2: 0, 1\n",
            &[],
            Refused(&[":", ","]),
        ),
        (
            "a colon after a name, a tab, under two names",
            "who\twhom\nanna:\tbruno\nbruno:\tcarla\n",
            &[],
            Refused(&[":", "tab"]),
        ),
        (
            "a colon after one name alone",
            "anna: bruno\nbruno carla\n",
            &[],
            Edges("anna:>bruno ; bruno>carla"),
        ),
        (
            "tab after |, with a header",
            "from|\tto|\tnote\n\
            anna|\tbruno|\ta\n",
            &[],
            Edges("anna>bruno"),
        ),
    ];
    for (name, text, asked, expected) in tables {
        let mut options = TextOptions::default();
        let mut invalid = 0;
        for &(option, value) in *asked {
            let value = value.to_owned();
            match option {
                "source" => options.source = Some(value),
                "target" => options.target = Some(value),
                "weight" => options.weight = Some(value),
                "time" => options.time = Some(value),
                "invalid" => invalid = value.parse().unwrap(),
                _ => unreachable!("{option}"),
            }
        }
        let source = MemorySource::new(text.as_bytes());
        match TextReader::open_within(source, &options, &Memory::unlimited()) {
            Ok(_) => {
                assert_same_everywhere(text.as_bytes(), &options);
                let (layout, rows, summary) = read(text.as_bytes(), &options);
                let ends = |(source, target, ..): &(String, String, _, _, _, _)| {
                    [source, target]
                        .map(|end| end.trim_start_matches('#'))
                        .join(">")
                };
                let found = rows.iter().map(ends).collect::<Vec<_>>().join(" ; ");
                let by = layout.delimiter;
                match expected {
                    Edges(edges) => {
                        assert_eq!(found, *edges, "{name}: {by:?}");
                        assert_eq!(summary.invalid_rows, invalid, "{name}");
                    }
                    Wrong(edges) => assert_ne!(found, *edges, "{name}: this fault is gone"),
                    Refused(_) | InBrackets => panic!("{name}: read by {by:?}: {found}"),
                }
            }
            Err(TextError::Open(open)) => {
                let Question::Separator(marks) = open.question else {
                    panic!("{name}: {:?}", open.question);
                };
                let marks: Vec<_> = marks.iter().filter_map(|mark| mark.name()).collect();
                let Refused(expected) = expected else {
                    panic!("{name}: refused with {marks:?}");
                };
                assert_eq!(marks, *expected, "{name}");
            }
            Err(TextError::InBrackets { line, .. }) => {
                assert!(matches!(expected, InBrackets), "{name}: line {line}");
            }
            Err(error) => panic!("{name}: {error}"),
        }
    }
}

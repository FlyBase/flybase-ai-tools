#!/usr/bin/env perl
use strict;
use warnings;
use DB_File;
use Encode qw(decode FB_CROAK);
use Fcntl qw(O_RDONLY);
use File::Basename qw(basename);
use IO::Uncompress::Gunzip qw($GunzipError);
use JSON::PP;

# Emits a small term-report projection of one FlyBase website release.
my ($root, $release) = @ARGV;
die "Usage: $0 FLYBASE_SERVER_ROOT FBYYYY_NN > release-terms.json\n"
    unless @ARGV == 2 && $release =~ /\AFB[0-9]{4}_[0-9]{2}\z/;
my $downloads = "$root/data/downloads";
my $current = readlink "$downloads/current";
die "$downloads/current does not identify $release\n"
    unless defined($current) && basename($current) eq $release;

my $gobo = "$root/indices/crossrefs/gobo";
my $term_id = qr/(?:FBbi|CHEBI):[0-9]+/;
my %files = (
    GO => 'go-basic.obo.gz', FBbt => 'fly_anatomy.obo.gz',
    FBcv => 'flybase_controlled_vocabulary.obo.gz', FBdv => 'fly_development.obo.gz',
    FBsv => 'flybase_stock_vocabulary.obo.gz', DOID => 'doid.obo.gz',
    SO => 'so-simple.obo.gz', MI => 'psi-mi.obo.gz',
    FBbi => 'image.obo.gz', CHEBI => 'slice.chebi.obo.gz',
);
sub obo_unescape {
    my ($text) = @_;
    $text =~ s/\\(.)/$1 eq 'n' ? "\n" : $1 eq 't' ? "\t" : $1 eq 'W' ? " " : $1/ge;
    return $text;
}

sub obo_reference {
    my ($text, $id) = @_;
    $text =~ /\A((?:[^\s\\]|\\.)+)(?:\s+(.*))?\z/
        or die "Invalid OBO reference on $id\n";
    my ($identifier, $annotation) = ($1, $2);
    return {
        id => obo_unescape($identifier),
        defined($annotation) ? (annotation => $annotation) : (),
    };
}

sub obo_reference_list {
    my ($text, $id) = @_;
    return [] if $text eq '';
    my @refs;
    # A comma separates references only outside a quoted description or escape.
    while ($text =~ /\G\s*((?:[^,"\\]|\\.|"(?:[^"\\]|\\.)*")+?)[ \t]*(?:,|\z)/gc) {
        push @refs, obo_reference($1, $id);
    }
    die "Invalid OBO reference list on $id\n" unless (pos($text) // 0) == length($text);
    return \@refs;
}

my (%obo, %history, %history_counts);
for my $prefix (sort keys %files) {
    my $path = "$downloads/$release/ontologies/$files{$prefix}";
    my $stream = IO::Uncompress::Gunzip->new($path, Strict => 1)
        or die "$path: $GunzipError\n";
    my ($id, $is_term, $entry);
    while (my $line = <$stream>) {
        if ($line =~ /^\[([^]]+)\]/) {
            $is_term = $1 eq 'Term';
            undef $id;
            undef $entry;
        }
        next unless $is_term;
        if ($line =~ /^id: ($prefix:[0-9]+)\s*$/) {
            $id = $1;
            die "Duplicate OBO term $id\n" if exists $history{$id};
            $entry = $history{$id} = {};
            ++$history_counts{$prefix};
            $obo{$id} = [] if $id =~ /\A$term_id\z/;
        } elsif (defined($id) && $line =~ /^(alt_id|replaced_by|consider): (\S+)/) {
            my ($tag, $value) = ($1, $2);
            push @{ $entry->{$tag} }, $value;
            push @{ $obo{$id} }, $value
                if $tag eq 'alt_id' && exists $obo{$id} && $value =~ /\A$prefix:[0-9]+\z/;
        } elsif (defined($id) && $line =~ /^is_obsolete: true\s*$/) {
            $entry->{is_obsolete} = JSON::PP::true;
        } elsif (defined($id) && $line =~ /^xref: (\S.*?)\s*$/) {
            my $value = $1;
            push @{ $entry->{references}{xrefs} }, obo_reference(decode('UTF-8', $value, FB_CROAK), $id);
        } elsif (defined($id) && $line =~ /^(def|synonym): /) {
            my $tag = $1;
            my $value = decode('UTF-8', $line, FB_CROAK);
            $value =~ /\A$tag: "((?:[^"\\]|\\.)*)"(?:\s+[^\[\s]+)*\s+\[((?:[^"\\\]]|\\.|"(?:[^"\\]|\\.)*")*)\]/
                or die "Invalid OBO $tag citations on $id\n";
            my ($label, $references) = ($1, $2);
            next unless length($references);
            my $parsed = obo_reference_list($references, $id);
            if ($tag eq 'def') {
                push @{ $entry->{references}{definition_references} }, @$parsed;
            } else {
                push @{ $entry->{references}{synonym_references} }, {
                    synonym => obo_unescape($label), references => $parsed,
                };
            }
        }
    }
    die "$path: $GunzipError\n" unless $stream->eof && $stream->close;
    die "$path: no $prefix terms\n" unless $history_counts{$prefix};
}

sub open_index {
    my ($name, $rows) = @_;
    my $path = "$gobo/$name.bdbhash";
    tie %$rows, 'DB_File', $path, O_RDONLY, 0, $DB_HASH or die "$path: $!\n";
}

my (%definitions, %decoder, %terms, %term_counts, %aliases, %ambiguous_aliases, %edge_labels);
open_index('GODefinitions', \%definitions);
open_index('GODecoder', \%decoder);

# GODefinitions also stores rows containing only annotation hit counts.
# Only actual [Term] stanzas represent ontology terms.
while (my ($id, $raw) = each %definitions) {
    next unless $id =~ /\A$term_id\z/ && $raw =~ /^\[Term\]\t/;
    my ($stanza_id, $name) = $raw =~ /^\[Term\]\tid: (\S+)\tname: ([^\t]+)/;
    die "Invalid GOBO term $id\n"
        unless defined($stanza_id) && $stanza_id eq $id && exists $decoder{$id}
            && (split /\t/, $decoder{$id}, 2)[0] eq $name;
    die "GOBO term $id is absent from the release OBO files\n" unless exists $obo{$id};
    my ($prefix) = split /:/, $id;
    my $term = $terms{$id} = {
        name => decode('UTF-8', $name, FB_CROAK),
        definition => undef,
        comment => undef,
        is_obsolete => JSON::PP::false,
        synonyms => [],
        parents => [],
    };
    ++$term_counts{$prefix};
    for my $alias (@{ delete $obo{$id} }) {
        # Only unique alternate-only IDs can enter the legacy lookup map.
        next if exists $history{$alias} || exists $ambiguous_aliases{$alias};
        if (exists $aliases{$alias}) {
            $ambiguous_aliases{$alias} = 1;
            delete $aliases{$alias};
            next;
        }
        $aliases{$alias} = $id;
    }
    my %synonyms;
    for my $tag (split /\t/, decode('UTF-8', $raw, FB_CROAK)) {
        if ($tag =~ /\A(def|synonym): "((?:[^"\\]|\\.)*)"(?: (EXACT|BROAD|NARROW|RELATED)\b)?(?:\s|\z)/) {
            my ($kind, $text, $scope) = ($1, $2, $3);
            # Decode OBO escapes in quoted text after identifying the closing quote.
            $text = obo_unescape($text);
            if ($kind eq 'def') {
                $term->{definition} = $text;
            } else {
                my $scope_name = defined($scope) ? lc($scope) : undef;
                my $key = join "\0", $text, ($scope_name // '');
                $synonyms{$key} = { name => $text, scope => $scope_name };
            }
        } elsif ($tag =~ /\A(?:def|synonym):/) {
            die "Invalid quoted GOBO field on $id\n";
        } elsif ($tag =~ /\Acomment: (.*)\z/s) {
            $term->{comment} = $1;
        } elsif ($tag =~ /\A(?:[a-z_]+:|relationship: [^ ]+) ($term_id) ! (.*)\z/) {
            $edge_labels{$id}{$1} = $2;
        } elsif ($tag eq 'is_obsolete: true') {
            $term->{is_obsolete} = JSON::PP::true;
        }
    }
    $term->{synonyms} = [map { $synonyms{$_} } sort keys %synonyms];
}
# The same decoder maps chemical records to their released ChEBI roles.
my %chemical_roles;
my $role_count = 0;
while (my ($chemical, $raw) = each %decoder) {
    next unless $chemical =~ /\AFBch[0-9]{7}\z/;
    my @roles = grep { /\ACHEBI:[0-9]+\z/ && exists $decoder{$_} } split /\t/, $raw;
    next unless @roles;
    my %seen;
    for my $role (@roles) {
        die "Unknown or duplicate role $role for $chemical\n" unless exists $terms{$role} && !$seen{$role}++;
    }
    $chemical_roles{$chemical} = [sort @roles];
    $role_count += @roles;
}
untie %decoder;
untie %definitions;
die "Missing indexed terms: " . join(', ', sort keys %obo) . "\n" if %obo;
die "Missing ontology in GOBO\n" unless $term_counts{FBbi} && $term_counts{CHEBI};
for my $alias (keys %aliases) {
    die "Alternate ID also appears as a term: $alias\n" if exists $terms{$alias};
}

opendir my $index_dir, $gobo or die "$gobo: $!\n";
my @relationships = sort map { /\A([a-z_]+)\.parents\.bdbhash\z/ ? $1 : () } readdir $index_dir;
closedir $index_dir or die "$gobo: $!\n";
die "Missing is_a GOBO index\n" unless grep { $_ eq 'is_a' } @relationships;
my (%parents, %children);
my $edge_count = 0;
for my $relationship (@relationships) {
    my %rows;
    open_index("$relationship.parents", \%rows);
    for my $id (keys %terms) {
        for my $parent (split /\t/, ($rows{$id} // '')) {
            my $label = exists $terms{$parent} ? $terms{$parent}{name} : $edge_labels{$id}{$parent};
            die "Missing GOBO parent label for $parent of $id\n" unless defined $label;
            push @{ $terms{$id}{parents} }, {
                relationship => $relationship, term_id => $parent, name => $label,
            };
            ++$edge_count;
            $parents{$id}{$parent} = 1;
            $children{$parent}{$id} = 1;
        }
    }
    untie %rows;
}

# Prove the typed projection includes every edge found in the website's untyped indexes.
for my $direction ([parents => \%parents], [children => \%children]) {
    my ($name, $edges) = @$direction;
    my %rows;
    open_index($name, \%rows);
    for my $id (keys %terms) {
        my @actual = sort split /\t/, ($rows{$id} // '');
        my @expected = sort keys %{ $edges->{$id} // {} };
        die "Inconsistent GOBO $name of $id\n" unless "@actual" eq "@expected";
    }
    untie %rows;
}

binmode STDOUT or die "stdout: $!\n";
print JSON::PP->new->utf8->canonical->encode({
    release => $release,
    term_counts => \%term_counts,
    alias_count => scalar keys %aliases,
    edge_count => $edge_count,
    ontology_history => {
        sources => \%files, term_counts => \%history_counts, terms => \%history,
        external_references => JSON::PP::true,
    },
    chemical_roles => { edge_count => $role_count, by_chemical => \%chemical_roles },
    terms => \%terms,
    aliases => \%aliases,
}), "\n" or die "stdout: $!\n";
close STDOUT or die "stdout: $!\n";
